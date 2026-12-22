import subprocess
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer

import pytest

pytest.importorskip('opentimestamps')

from opentimestamps.core.notary import BitcoinBlockHeaderAttestation, PendingAttestation
from opentimestamps.core.op import OpSHA256
from opentimestamps.core.serialize import BytesSerializationContext
from opentimestamps.core.timestamp import Timestamp

from hourly.timestamp import bitcoin_height, commit_bytes, read_proof


class Calendar:
    """A calendar server that puts hashes in block 800000 when told to"""

    def __init__(self):
        self.received = []
        self.confirmed = False
        calendar = self

        class Handler(BaseHTTPRequestHandler):
            def reply(self, msg, attestation):
                timestamp = Timestamp(msg)
                timestamp.attestations.add(attestation)
                context = BytesSerializationContext()
                timestamp.serialize(context)
                self.send_response(200)
                self.end_headers()
                self.wfile.write(context.getbytes())

            def do_POST(self):
                msg = self.rfile.read(int(self.headers['Content-Length']))
                calendar.received.append(msg)
                self.reply(msg, PendingAttestation(calendar.url))

            def do_GET(self):
                msg = bytes.fromhex(self.path.split('/')[-1])
                if calendar.confirmed and msg in calendar.received:
                    self.reply(msg, BitcoinBlockHeaderAttestation(800000))
                else:
                    self.send_error(404)

            def log_message(self, *args):
                pass

        self.server = HTTPServer(('127.0.0.1', 0), Handler)
        self.url = 'http://127.0.0.1:{}'.format(self.server.server_port)
        threading.Thread(target = self.server.serve_forever, daemon = True).start()


@pytest.fixture
def calendar():
    calendar = Calendar()
    yield calendar
    calendar.server.shutdown()


def enable(project, *urls):
    project.config("timestamp:\n  enabled: true\n  timeout: 5\n  calendars: [{}]\n".format(', '.join(urls)))


def test_off_by_default(project):
    project.run('hourly-in')
    assert project.messages() == ['first commit', 'clock-in']


def test_proofs_are_kept_in_the_repo(project, calendar):
    enable(project, calendar.url)
    project.run('hourly-in')
    clock_in = project.repo.commit('HEAD~1')
    project.run('hourly-out', 'commit.message=done')
    clock_out = project.repo.commit('HEAD~1')

    assert project.messages() == [
        'first commit',
        'clock-in', 'timestamp {}\n'.format(clock_in.hexsha[:7]),
        'clock-out: done', 'timestamp {}\n'.format(clock_out.hexsha[:7])]
    assert project.repo.git.ls_files('.hourly/timestamps').split() == sorted(
        '.hourly/timestamps/{}.ots'.format(commit) for commit in (clock_in, clock_out))

    # the extra commits must not be read as work
    assert '1 sessions' in project.run('hourly-report', 'vis=null')

    # the proof is for the commit as printed by git, and only a salted hash was sent
    raw = subprocess.check_output(['git', 'cat-file', 'commit', clock_in.hexsha], cwd = project.path)
    assert raw == commit_bytes(project.repo, clock_in.hexsha)
    proof = read_proof(project.path / '.hourly' / 'timestamps' / (clock_in.hexsha + '.ots'))
    assert proof.file_digest == OpSHA256()(raw)
    assert proof.file_digest not in calendar.received


def test_upgrade(project, calendar):
    enable(project, calendar.url)
    project.run('hourly-in')
    clock_in = project.repo.commit('HEAD~1').hexsha
    filename = project.path / '.hourly' / 'timestamps' / (clock_in + '.ots')

    assert '{}  pending  clock-in'.format(clock_in[:7]) in project.run('hourly-timestamp')
    assert len(project.messages()) == 3  # nothing changed, so nothing to commit

    # something else is staged, and must stay out of the proof's commit
    (project.path / 'draft.txt').write_text('not ready')
    project.repo.index.add(['draft.txt'])

    calendar.confirmed = True
    assert '{}  in Bitcoin block 800000  clock-in'.format(clock_in[:7]) in project.run('hourly-timestamp')
    assert bitcoin_height(read_proof(filename)) == 800000
    assert project.messages()[-1] == 'timestamp upgrade\n'
    assert list(project.repo.head.commit.stats.files) == ['.hourly/timestamps/{}.ots'.format(clock_in)]
    assert project.repo.git.diff('--cached', '--name-only') == 'draft.txt'


def test_one_calendar_is_enough(project, calendar):
    enable(project, 'http://127.0.0.1:1', calendar.url)
    assert 'timestamped' in project.run('hourly-in')


def test_clock_works_without_calendars(project):
    enable(project, 'http://127.0.0.1:1')
    assert 'Your time was recorded, but not timestamped' in project.run('hourly-in')
    assert project.messages() == ['first commit', 'clock-in']
    assert not (project.path / '.hourly' / 'timestamps').exists()


def test_altered_proof_is_reported(project, calendar):
    enable(project, calendar.url)
    project.run('hourly-in')
    proofs = project.path / '.hourly' / 'timestamps'
    clock_in = project.repo.commit('HEAD~1').hexsha
    first = project.repo.commit('HEAD~2').hexsha
    (proofs / (clock_in + '.ots')).rename(proofs / (first + '.ots'))
    assert 'proof does not match the commit' in project.run('hourly-timestamp')


def test_unknown_calendars_are_not_contacted(project, calendar):
    enable(project, calendar.url)
    project.run('hourly-in')
    calendar.confirmed = True
    enable(project, 'http://127.0.0.1:1')
    assert 'pending' in project.run('hourly-timestamp')
