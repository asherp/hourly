"""OpenTimestamps proofs for clock-in and clock-out commits

A proof shows that a commit already existed at some point in time, because a
hash of the commit was included in a Bitcoin block. It does not show who made
the commit, or that any work was done.

The proof of a commit cannot be part of that commit, so each proof is saved as
<commit hash>.ots and committed right after it. A proof covers the raw commit
object, so anyone with the repo can check it using the OpenTimestamps client:

    git cat-file commit <commit hash> > commit
    ots verify -f commit .hourly/timestamps/<commit hash>.ots

New proofs are pending. The calendar servers that receive them batch many
hashes into one Bitcoin transaction, which usually takes a few hours. After
that the proof must be upgraded once, to add the path to the Bitcoin block.
From then on it does not depend on the calendars.
"""
import io
import os

import git
import hydra

from hourly.cli.config import quote_overrides

ots_not_installed = """
You must install opentimestamps to timestamp your work:
    pip install "hourly[timestamps]"
    See https://opentimestamps.org for more info
"""

# must not contain the word "clock", or hourly would read it as a clock-in or out
COMMIT_MESSAGE = "timestamp {}"


class TimestampError(Exception):
    """A timestamp could not be made"""


def is_installed():
    try:
        import opentimestamps
    except ImportError:
        return False
    return True


def commit_bytes(repo, commit_hash):
    """The raw commit object, exactly as printed by git cat-file commit"""
    return repo.odb.stream(bytes.fromhex(commit_hash)).read()


def read_proof(filename):
    from opentimestamps.core.serialize import StreamDeserializationContext
    from opentimestamps.core.timestamp import DetachedTimestampFile
    with open(filename, 'rb') as proof_file:
        return DetachedTimestampFile.deserialize(StreamDeserializationContext(proof_file))


def write_proof(filename, proof):
    from opentimestamps.core.serialize import StreamSerializationContext
    # serialize first, so that a failure cannot leave a broken file behind
    contents = io.BytesIO()
    proof.serialize(StreamSerializationContext(contents))
    os.makedirs(os.path.dirname(filename), exist_ok = True)
    with open(filename, 'wb') as proof_file:
        proof_file.write(contents.getvalue())


def stamp(data, calendars, timeout):
    """Submits a hash of data to the calendars and returns the pending proof

    Only a salted hash is sent, so calendars learn nothing about the commit.
    """
    from opentimestamps.calendar import RemoteCalendar
    from opentimestamps.core.op import OpAppend, OpSHA256
    from opentimestamps.core.timestamp import DetachedTimestampFile

    proof = DetachedTimestampFile.from_fd(OpSHA256(), io.BytesIO(data))
    salted = proof.timestamp.ops.add(OpAppend(os.urandom(16))).ops.add(OpSHA256())

    errors = []
    for url in calendars:
        try:
            salted.merge(RemoteCalendar(url, user_agent = 'hourly').submit(salted.msg, timeout = timeout))
        except Exception as error: # one calendar failing should not stop the others
            errors.append("{}: {}".format(url, error))
    if len(errors) == len(calendars):
        raise TimestampError("no calendar accepted the timestamp\n\t" + "\n\t".join(errors))
    return proof


def bitcoin_height(proof):
    """The earliest Bitcoin block the proof refers to, or None while pending"""
    from opentimestamps.core.notary import BitcoinBlockHeaderAttestation
    heights = [attestation.height for _, attestation in proof.timestamp.all_attestations()
               if isinstance(attestation, BitcoinBlockHeaderAttestation)]
    return min(heights) if heights else None


def upgrade(proof, calendars, timeout):
    """Adds the path to the Bitcoin block, if there is one yet. True if it changed"""
    from opentimestamps.calendar import DEFAULT_CALENDAR_WHITELIST, RemoteCalendar
    from opentimestamps.core.notary import PendingAttestation

    changed = False
    for timestamp in list(walk(proof.timestamp)):
        for attestation in list(timestamp.attestations):
            if not isinstance(attestation, PendingAttestation):
                continue
            # the address comes from a file in the repo, so only contact known calendars
            if attestation.uri not in DEFAULT_CALENDAR_WHITELIST and attestation.uri not in calendars:
                continue
            try:
                found = RemoteCalendar(attestation.uri, user_agent = 'hourly').get_timestamp(
                    timestamp.msg, timeout = timeout)
                before = set(timestamp.all_attestations())
                timestamp.merge(found)
                changed |= set(timestamp.all_attestations()) != before
            except Exception: # not in a block yet, or unreachable: try again next time
                continue
    return changed


def walk(timestamp):
    yield timestamp
    for child in timestamp.ops.values():
        yield from walk(child)


def proof_files(directory):
    if not os.path.isdir(directory):
        return []
    return [os.path.join(directory, name)
            for name in sorted(os.listdir(directory)) if name.endswith('.ots')]


def upgrade_all(cfg, directory):
    """Upgrades every pending proof and returns the files that changed"""
    changed = []
    for filename in proof_files(directory):
        try:
            proof = read_proof(filename)
        except Exception as error:
            print("could not read {}: {}".format(filename, error))
            continue
        if bitcoin_height(proof) is None:
            if upgrade(proof, list(cfg.timestamp.calendars), cfg.timestamp.timeout):
                write_proof(filename, proof)
                changed.append(filename)
    return changed


def commit_proofs(repo, filenames, message):
    """Commits only the proofs, leaving anything else that is staged alone"""
    repo.git.add('--force', '--', *filenames)
    repo.git.commit('--quiet', '--no-verify', '--no-gpg-sign', '-m', message, '--', *filenames)


def proof_directory(cfg, repo):
    return os.path.join(repo.working_tree_dir, cfg.timestamp.directory)


def timestamp_commit(cfg, repo, commit):
    """Timestamps a clock-in or clock-out. Failing to do so never stops the clock"""
    if not is_installed():
        print(ots_not_installed)
        return

    directory = proof_directory(cfg, repo)
    try:
        proof = stamp(commit_bytes(repo, commit.hexsha), list(cfg.timestamp.calendars), cfg.timestamp.timeout)
        filename = os.path.join(directory, commit.hexsha + '.ots')
        write_proof(filename, proof)
        commit_proofs(repo, [filename], COMMIT_MESSAGE.format(commit.hexsha[:7]))
        print("timestamped {}".format(commit.hexsha[:7]))
    except (TimestampError, OSError, git.GitCommandError) as error:
        print("Your time was recorded, but not timestamped: {}".format(error))


def run(cfg):
    """Upgrades pending proofs, commits them, and lists every proof"""
    from hourly.cli.main import get_base_dir

    if not is_installed():
        print(ots_not_installed)
        return

    repo = git.Repo(get_base_dir(cfg.repo.gitdir))
    directory = proof_directory(cfg, repo)

    changed = upgrade_all(cfg, directory)
    if changed:
        commit_proofs(repo, changed, "timestamp upgrade")

    filenames = proof_files(directory)
    if not filenames:
        print("no timestamps found in {}".format(directory))
    for filename in filenames:
        print(describe(repo, filename))


def describe(repo, filename):
    commit_hash = os.path.splitext(os.path.basename(filename))[0]
    try:
        proof = read_proof(filename)
    except Exception as error:
        return "{}  unreadable: {}".format(commit_hash[:7], error)

    from opentimestamps.core.op import OpSHA256
    try:
        message = repo.commit(commit_hash).summary
        digest = OpSHA256().hash_fd(io.BytesIO(commit_bytes(repo, commit_hash)))
    except Exception:
        return "{}  commit not found in this repo".format(commit_hash[:7])
    if digest != proof.file_digest:
        return "{}  proof does not match the commit: {}".format(commit_hash[:7], message)

    height = bitcoin_height(proof)
    status = "pending" if height is None else "in Bitcoin block {}".format(height)
    return "{}  {}  {}".format(commit_hash[:7], status, message)


@hydra.main(config_path = "cli/conf", config_name = "config", version_base = "1.3")
def cli_timestamp(cfg):
    from hourly.cli.main import config_override
    run(config_override(cfg))


def hourly_timestamp():
    import sys
    quote_overrides(sys.argv)
    cli_timestamp()
