//! Clocking in and out, and committing work along the way.

use std::path::Path;

use jiff::ZonedDateTime;
use jiff::tz::TimeZone;

use crate::clock::{Clock, Punch, time_back};
use crate::config::{Column, Config};
use crate::git::{Author, Repo};
use crate::time::format_time;
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Committed {
    pub hash: String,
    pub message: String,
}

/// Commits a clock in, a clock out or an ordinary message, with an entry in
/// the work log.
pub fn commit(repo: &Repo, config: &Config, punch: Option<Punch>) -> Result<Committed> {
    let note = config.commit.message.as_deref().unwrap_or_default();
    let log = &config.work_log;
    let (message, entry) = match punch {
        None if note.is_empty() => {
            return Err(Error::Config("there is no message to commit".into()));
        }
        None => (note.to_string(), format!("{} {note}\n", log.bullet)),
        Some(punch) => {
            let message = clock_message(punch, note, config.commit.tminus.as_deref())?;
            check_state(repo, config, punch)?;
            let header = "#".repeat(log.header_depth);
            let now = ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S%.6f");
            let gap = if punch == Punch::In { "\n" } else { "" };
            let entry = format!("{gap}{header} {now}: {message}\n\n");
            (message, entry)
        }
    };

    let path = repo.root().join(&log.filename);
    let before = prepend(&path, &entry)?;
    let hash = repo.commit(&path, &message).inspect_err(|_| {
        // so that trying again doesn't leave a second entry
        let _ = match &before {
            Some(before) => std::fs::write(&path, before),
            None => std::fs::remove_file(&path),
        };
    })?;
    Ok(Committed { hash, message })
}

fn clock_message(punch: Punch, note: &str, tminus: Option<&str>) -> Result<String> {
    let word = punch.words()[0];
    let back = tminus
        .map(|back| back.trim_matches(['T', '-']))
        .filter(|back| !back.is_empty())
        .map(|back| format!("T-{back}"));
    let details: Vec<&str> = back
        .as_deref()
        .into_iter()
        .chain((!note.is_empty()).then_some(note))
        .collect();
    let message = if details.is_empty() {
        word.to_string()
    } else {
        format!("{word}: {}", details.join(" "))
    };

    // refuse now what a report would trip over later
    if let Err(written) = time_back(&message) {
        return Err(Error::Config(format!(
            "T-{written} is not a length of time such as T-30m"
        )));
    }
    let other = match punch {
        Punch::In => Punch::Out,
        Punch::Out => Punch::In,
    };
    if other.is_in(note, false) {
        return Err(Error::Config(format!(
            "a {word} message can't also say \"{}\", because it would be counted as both",
            other.words()[0]
        )));
    }
    Ok(message)
}

/// Refuses to clock in twice, or out twice
fn check_state(repo: &Repo, config: &Config, punch: Punch) -> Result<()> {
    let author = repo.current_author()?;
    let last = repo
        .commits(None)?
        .into_iter()
        .rev()
        .filter(|commit| !config.repo.errant_clocks.contains(&commit.hash))
        .filter(|commit| {
            let by = Author {
                name: commit.name.clone(),
                email: commit.email.clone(),
            };
            identity(&by, &config.commit.identity) == identity(&author, &config.commit.identity)
        })
        .find(|commit| Punch::of(&commit.message).is_some());
    let Some(last) = last.filter(|commit| Punch::of(&commit.message) == Some(punch)) else {
        return Ok(());
    };

    let time = Clock::new(last)?.time;
    let hours = (ZonedDateTime::now().timestamp().as_second() - time) as f64 / 3600.0;
    let (problem, word) = match punch {
        Punch::In => ("You are still clocked in!", "in"),
        Punch::Out => ("You already clocked out!", "out"),
    };
    Err(Error::AlreadyClocked(format!(
        "{problem}\n\tlast clock {word}: {} ({hours:.2} hours ago)",
        format_time(time, &TimeZone::system()),
    )))
}

/// How a person is told apart from others, as set by commit.identity
pub fn identity(author: &Author, columns: &[Column]) -> Vec<String> {
    columns
        .iter()
        .filter_map(|column| match column {
            Column::Name => Some(author.name.clone()),
            Column::Email => Some(author.email.clone()),
            Column::Repo | Column::Branch => None,
        })
        .collect()
}

/// Adds text to the top of a file, and returns what was there before
fn prepend(path: &Path, text: &str) -> Result<Option<Vec<u8>>> {
    let failed = |source| Error::Io {
        path: path.display().to_string(),
        source,
    };
    let before = match std::fs::read(path) {
        Ok(contents) => Some(contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(failed(error)),
    };
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(failed)?;
    }
    let mut contents = text.as_bytes().to_vec();
    contents.extend(before.iter().flatten());
    std::fs::write(path, contents).map_err(failed)?;
    Ok(before)
}
