//! OpenTimestamps proofs for clock-in and clock-out commits.
//!
//! A proof shows that a commit existed by some time, because a hash of it is in
//! a Bitcoin block. It does not show who made the commit, or that work was done.
//!
//! Each proof is saved as `<commit hash>.ots` and committed right after the
//! commit it covers. New proofs are pending: calendar servers take a few hours
//! to get them into a block. After that they must be upgraded once, and then no
//! longer depend on the calendars.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use sha2::{Digest, Sha256};
use ureq::tls::{RootCerts, TlsConfig};

use crate::config::TimestampConfig;
use crate::git::Repo;
use crate::ots::{DetachedTimestamp, Op, Timestamp};
use crate::{Error, Result};

/// Run by Peter Todd, Riccardo Casatta and Bull Bitcoin
const KNOWN_CALENDARS: [&str; 3] = [
    ".calendar.opentimestamps.org",
    ".calendar.eternitywall.com",
    ".calendar.catallaxy.com",
];

const MAX_RESPONSE: u64 = 10_000;

/// Timestamps a commit, and commits the proof
pub fn stamp_commit(repo: &Repo, config: &TimestampConfig, hash: &str) -> Result<()> {
    let commit = repo
        .raw_commit(hash)?
        .ok_or_else(|| Error::Timestamp(format!("commit {hash} not found")))?;
    let proof = stamp(&commit, config)?;
    let folder = repo.root().join(&config.directory);
    std::fs::create_dir_all(&folder).map_err(|source| Error::Io {
        path: folder.display().to_string(),
        source,
    })?;
    let path = folder.join(format!("{hash}.ots"));
    write(&path, &proof)?;
    // must not contain the word "clock", or it would be read as a session
    repo.commit_only(&[path], &format!("timestamp {}", short(hash)))
}

/// Submits a hash of data to the calendars, and returns the pending proof.
///
/// Only a salted hash is sent, so calendars learn nothing about the data.
pub fn stamp(data: &[u8], config: &TimestampConfig) -> Result<DetachedTimestamp> {
    let mut salt = [0; 16];
    getrandom::fill(&mut salt)
        .map_err(|error| Error::Timestamp(format!("no random numbers: {error}")))?;
    let digest = Sha256::digest(data).to_vec();
    let salted = Op::Append(salt.to_vec()).apply(&digest);
    let sent = Op::Sha256.apply(&salted);

    let agent = agent(config);
    let answers: Vec<_> = std::thread::scope(|scope| {
        let requests: Vec<_> = config
            .calendars
            .iter()
            .map(|url| scope.spawn(|| submit(&agent, url, &sent)))
            .collect();
        requests
            .into_iter()
            .map(|request| request.join().unwrap_or_else(|_| Err("crashed".into())))
            .collect()
    });

    let mut leaf = Timestamp::new(sent);
    let mut errors = String::new();
    for (url, answer) in config.calendars.iter().zip(answers) {
        match answer {
            Ok(timestamp) => leaf.merge(timestamp),
            Err(error) => errors.push_str(&format!("\n\t{url}: {error}")),
        }
    }
    if leaf.ops.is_empty() && leaf.attestations.is_empty() {
        return Err(Error::Timestamp(format!(
            "no calendar accepted the timestamp{errors}"
        )));
    }

    let mut middle = Timestamp::new(salted);
    middle.ops.push((Op::Sha256, leaf));
    let mut timestamp = Timestamp::new(digest);
    timestamp.ops.push((Op::Append(salt.to_vec()), middle));
    Ok(DetachedTimestamp { timestamp })
}

/// Adds the path to the Bitcoin block to every pending proof that has one by
/// now, and commits the proofs that changed. Returns how many did.
pub fn upgrade_all(repo: &Repo, config: &TimestampConfig) -> Result<usize> {
    let agent = agent(config);
    let mut changed = Vec::new();
    for path in proof_files(repo, config)? {
        // list() reports the ones that can't be read
        let Ok(mut proof) = read(&path) else {
            continue;
        };
        if bitcoin_height(&proof).is_some() {
            continue;
        }
        let upgraded = proof.timestamp.upgrade(&mut |url, message| {
            // the address comes from a file in the repo, so only contact known calendars
            if !is_known(url) && !config.calendars.iter().any(|known| known == url) {
                return None;
            }
            // not in a block yet, or unreachable: try again next time
            fetch(&agent, url, message).ok()
        });
        if upgraded {
            write(&path, &proof)?;
            changed.push(path);
        }
    }
    if !changed.is_empty() {
        repo.commit_only(&changed, "timestamp upgrade")?;
    }
    Ok(changed.len())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// waiting for the calendars to get it into a block
    Pending,
    InBitcoinBlock(u64),
    /// the proof is for something other than the commit it is named after
    Mismatch,
    CommitNotFound,
    Unreadable(String),
}

/// A proof in the repo. It displays as one line of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proof {
    /// the hash of the commit it is for
    pub commit: String,
    /// the first line of the commit's message, if it was found
    pub subject: String,
    pub status: Status,
}

impl fmt::Display for Proof {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (commit, subject) = (short(&self.commit), &self.subject);
        match &self.status {
            Status::Pending => write!(f, "{commit}  pending  {subject}"),
            Status::InBitcoinBlock(height) => {
                write!(f, "{commit}  in Bitcoin block {height}  {subject}")
            }
            Status::Mismatch => {
                write!(f, "{commit}  proof does not match the commit: {subject}")
            }
            Status::CommitNotFound => write!(f, "{commit}  commit not found in this repo"),
            Status::Unreadable(error) => write!(f, "{commit}  unreadable: {error}"),
        }
    }
}

/// Every proof in the repo. This checks that each one is for its commit, but
/// not that Bitcoin agrees, which `ots verify` does.
pub fn list(repo: &Repo, config: &TimestampConfig) -> Result<Vec<Proof>> {
    proof_files(repo, config)?
        .into_iter()
        .map(|path| {
            let commit = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let mut subject = String::new();
            let status = match (read(&path), repo.raw_commit(&commit)?) {
                (Err(error), _) => Status::Unreadable(error),
                (_, None) => Status::CommitNotFound,
                (Ok(proof), Some(raw)) => {
                    subject = repo.subject(&commit)?;
                    if proof.digest() != &Sha256::digest(&raw)[..] {
                        Status::Mismatch
                    } else {
                        bitcoin_height(&proof).map_or(Status::Pending, Status::InBitcoinBlock)
                    }
                }
            };
            Ok(Proof {
                commit,
                subject,
                status,
            })
        })
        .collect()
}

/// The start of a commit's hash
pub fn short(hash: &str) -> &str {
    hash.get(..7).unwrap_or(hash)
}

/// The earliest Bitcoin block that the proof refers to
fn bitcoin_height(proof: &DetachedTimestamp) -> Option<u64> {
    let blocks = proof.timestamp.bitcoin();
    blocks.iter().map(|(height, _)| *height).min()
}

fn proof_files(repo: &Repo, config: &TimestampConfig) -> Result<Vec<PathBuf>> {
    let folder = repo.root().join(&config.directory);
    let failed = |source| Error::Io {
        path: folder.display().to_string(),
        source,
    };
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(failed(error)),
    };
    let mut files = entries
        .map(|entry| Ok(entry?.path()))
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(failed)?;
    files.retain(|path| path.extension().is_some_and(|extension| extension == "ots"));
    files.sort();
    Ok(files)
}

fn read(path: &PathBuf) -> std::result::Result<DetachedTimestamp, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    DetachedTimestamp::from_bytes(&bytes).map_err(|error| error.to_string())
}

fn write(path: &PathBuf, proof: &DetachedTimestamp) -> Result<()> {
    let bytes = proof
        .to_bytes()
        .map_err(|error| Error::Timestamp(error.to_string()))?;
    std::fs::write(path, bytes).map_err(|source| Error::Io {
        path: path.display().to_string(),
        source,
    })
}

fn is_known(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|host| {
        !host.contains(['/', ':']) && KNOWN_CALENDARS.iter().any(|known| host.ends_with(known))
    })
}

fn agent(config: &TimestampConfig) -> ureq::Agent {
    let timeout = Duration::try_from_secs_f64(config.timeout).unwrap_or(Duration::from_secs(10));
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .user_agent("hourly")
        .accept("application/vnd.opentimestamps.v1")
        // a calendar has no reason to send us elsewhere
        .max_redirects(0)
        .tls_config(
            // the computer's own certificates, as git and Python use
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .http_status_as_error(false)
        .build()
        .into()
}

type Answer = std::result::Result<Timestamp, String>;

fn submit(agent: &ureq::Agent, url: &str, digest: &[u8]) -> Answer {
    let url = format!("{}/digest", url.trim_end_matches('/'));
    answer(agent.post(url).send(digest), digest)
}

fn fetch(agent: &ureq::Agent, url: &str, message: &[u8]) -> Answer {
    let hex: String = message.iter().map(|byte| format!("{byte:02x}")).collect();
    let url = format!("{}/timestamp/{hex}", url.trim_end_matches('/'));
    answer(agent.get(url).call(), message)
}

fn answer(
    response: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    message: &[u8],
) -> Answer {
    let mut response = response.map_err(|error| error.to_string())?;
    if response.status() != 200 {
        return Err(format!("it answered {}", response.status()));
    }
    let body = response.body_mut().with_config().limit(MAX_RESPONSE);
    let bytes = body.read_to_vec().map_err(|error| error.to_string())?;
    Timestamp::parse(message, &bytes).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_calendars_are_contacted() {
        assert!(is_known("https://alice.btc.calendar.opentimestamps.org"));
        for url in [
            "http://alice.btc.calendar.opentimestamps.org",
            "https://alice.btc.calendar.opentimestamps.org:8080",
            "https://example.com/.calendar.opentimestamps.org",
            "https://calendar.opentimestamps.org.example.com",
        ] {
            assert!(!is_known(url), "{url}");
        }
    }
}
