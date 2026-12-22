//! Turning commit messages into working sessions.

use regex::Regex;

use crate::git::Commit;
use crate::time::parse_duration;
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Punch {
    In,
    Out,
}

impl Punch {
    /// The words that mark this in a commit message
    pub fn words(self) -> [&'static str; 2] {
        match self {
            Punch::In => ["clock-in", "clock in"],
            Punch::Out => ["clock-out", "clock out"],
        }
    }

    fn position(self, message: &str, case_sensitive: bool) -> Option<usize> {
        let message = if case_sensitive {
            message.to_string()
        } else {
            message.to_ascii_lowercase()
        };
        self.words()
            .iter()
            .filter_map(|words| message.find(words))
            .min()
    }

    /// Whether a report would count this message as a clock in (or out)
    pub fn is_in(self, message: &str, case_sensitive: bool) -> bool {
        self.position(message, case_sensitive).is_some()
    }

    /// What a message mainly says: the first of the two that it mentions
    pub fn of(message: &str) -> Option<Self> {
        [Punch::In, Punch::Out]
            .into_iter()
            .filter_map(|punch| Some((punch.position(message, false)?, punch)))
            .min_by_key(|(position, _)| *position)
            .map(|(_, punch)| punch)
    }
}

/// A commit that clocks in or out
#[derive(Debug, Clone)]
pub struct Clock {
    pub commit: Commit,
    /// the commit's time, less any `T-30m` in its message
    pub time: i64,
}

impl Clock {
    pub fn new(commit: Commit) -> Result<Self> {
        let back = time_back(&commit.message).map_err(|written| {
            Error::History(format!(
                "commit {} says T-{written}, which is not a length of time such as T-30m. \
                 To leave this commit out, add its full hash to repo.errant_clocks",
                commit.hash
            ))
        })?;
        Ok(Self {
            time: commit.time - back,
            commit,
        })
    }
}

/// How far back `T-30m` moves a clock in or out, in seconds. The error is the
/// text after `T-`, if it can't be read.
pub fn time_back(message: &str) -> std::result::Result<i64, String> {
    let after = message.match_indices("T-").find_map(|(start, mark)| {
        // not the end of a longer word, as in PORT-30
        let inside_word = message[..start].ends_with(|c: char| c.is_alphanumeric());
        (!inside_word).then(|| &message[start + mark.len()..])
    });
    match after {
        None => Ok(0),
        Some(after) => {
            let written = after.split_whitespace().next().unwrap_or_default();
            parse_duration(written).ok_or_else(|| written.to_string())
        }
    }
}

/// Which clock commits count
#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub start: Option<i64>,
    pub end: Option<i64>,
    /// full hashes of commits to skip
    pub errant: Vec<String>,
    pub case_sensitive: bool,
}

impl Filter {
    fn covers(&self, time: i64) -> bool {
        self.start.is_none_or(|start| time >= start) && self.end.is_none_or(|end| time <= end)
    }

    /// The commits that clock in or out, in order of their adjusted times
    pub fn clocks(&self, commits: impl IntoIterator<Item = Commit>) -> Result<Vec<Clock>> {
        let mut clocks = Vec::new();
        for commit in commits {
            let is_clock = [Punch::In, Punch::Out]
                .iter()
                .any(|punch| punch.is_in(&commit.message, self.case_sensitive));
            if is_clock && self.covers(commit.time) && !self.errant.contains(&commit.hash) {
                clocks.push(Clock::new(commit)?);
            }
        }
        clocks.retain(|clock| self.covers(clock.time));
        clocks.sort_by_key(|clock| clock.time);
        Ok(clocks)
    }
}

#[derive(Debug, Clone)]
pub struct Session {
    /// position among the person's sessions, before any were ignored
    pub index: usize,
    pub clock_in: Clock,
    pub clock_out: Clock,
}

impl Session {
    pub fn seconds(&self) -> i64 {
        self.clock_out.time - self.clock_in.time
    }
}

/// One person's sessions in one repo
#[derive(Debug, Clone)]
pub struct Paired {
    pub sessions: Vec<Session>,
    pub clock_ins: usize,
    pub clock_outs: usize,
}

impl Paired {
    /// Whether some commit has no partner, other than a session still under way
    pub fn is_mismatched(&self) -> bool {
        self.clock_ins != self.clock_outs && self.clock_ins != self.clock_outs + 1
    }
}

/// Pairs the first clock in with the first clock out, and so on
pub fn pair(clocks: &[Clock], ignore: Option<&Regex>, case_sensitive: bool) -> Paired {
    let all = |punch: Punch| -> Vec<&Clock> {
        clocks
            .iter()
            .filter(|clock| punch.is_in(&clock.commit.message, case_sensitive))
            .collect()
    };
    let (ins, outs) = (all(Punch::In), all(Punch::Out));
    let ignored =
        |clock: &Clock| ignore.is_some_and(|pattern| pattern.is_match(&clock.commit.message));
    let sessions = ins
        .iter()
        .zip(&outs)
        .enumerate()
        .filter(|(_, (clock_in, clock_out))| !ignored(clock_in) && !ignored(clock_out))
        .map(|(index, (clock_in, clock_out))| Session {
            index,
            clock_in: (*clock_in).clone(),
            clock_out: (*clock_out).clone(),
        })
        .collect();
    Paired {
        sessions,
        clock_ins: ins.len(),
        clock_outs: outs.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(message: &str, time: i64) -> Commit {
        Commit {
            hash: format!("{time:040}"),
            time,
            name: "Ada".into(),
            email: "ada@example.com".into(),
            message: message.into(),
        }
    }

    #[test]
    fn time_back_is_read_from_the_message() {
        assert_eq!(time_back("clock-in: T-30m fix login"), Ok(1800));
        assert_eq!(time_back("clock in T-1hr"), Ok(3600));
        assert_eq!(time_back("clock-in: T-30m\n\ndetails"), Ok(1800));
        assert_eq!(time_back("clock-in: IMPORT-5"), Ok(0));
        assert_eq!(time_back("clock-in: T-shirt"), Err("shirt".into()));
    }

    #[test]
    fn the_first_mention_decides() {
        assert_eq!(Punch::of("Clock-In: fix clock-out"), Some(Punch::In));
        assert_eq!(Punch::of("clock out"), Some(Punch::Out));
        assert_eq!(Punch::of("fix the clock"), None);
    }

    #[test]
    fn a_session_under_way_is_left_out() {
        let commits = [("clock-in", 0), ("clock-out", 60), ("clock-in", 90)];
        let clocks = Filter::default()
            .clocks(commits.map(|(message, time)| commit(message, time)))
            .unwrap();
        let paired = pair(&clocks, None, false);
        assert_eq!(paired.sessions.len(), 1);
        assert_eq!(paired.sessions[0].seconds(), 60);
        assert!(!paired.is_mismatched());
    }

    #[test]
    fn unreadable_times_can_be_marked_errant() {
        let bad = commit("clock-in: T-shirt", 5);
        let mut filter = Filter::default();
        let error = filter.clocks([bad.clone()]).unwrap_err().to_string();
        assert!(error.contains(&bad.hash), "{error}");
        filter.errant.push(bad.hash.clone());
        assert!(filter.clocks([bad]).unwrap().is_empty());
    }
}
