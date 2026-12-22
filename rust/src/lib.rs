//! Track working hours in a git repo's commit messages.
//!
//! A session starts at a commit whose message says `clock-in` and ends at one
//! that says `clock-out`. This crate reads and writes the same commits, work
//! logs and `hourly.yaml` files as the Python package of the same name.

pub mod clock;
pub mod config;
pub mod git;
pub mod ots;
pub mod punch;
pub mod report;
pub mod time;
pub mod timestamp;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// git could not be started, or refused to do what was asked
    #[error("{0}")]
    Git(String),
    /// a setting is wrong, in hourly.yaml or on the command line
    #[error("{0}")]
    Config(String),
    /// the commit history cannot be read as working hours
    #[error("{0}")]
    History(String),
    /// clocking in while clocked in, or out while clocked out
    #[error("{0}")]
    AlreadyClocked(String),
    /// a proof of when something was committed could not be made
    #[error("{0}")]
    Timestamp(String),
    #[error("{path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

pub type Result<T> = std::result::Result<T, Error>;
