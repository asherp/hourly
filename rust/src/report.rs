//! Adding up hours across repos, branches and people.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use jiff::tz::TimeZone;

use crate::clock::{Clock, Filter, Session, pair};
use crate::config::{Column, Config};
use crate::git::{Author, Repo};
use crate::punch::identity;
use crate::time::{format_duration, format_time, parse_date, zoned};
use crate::{Error, Result};

/// A session, and where it was worked
#[derive(Debug, Clone)]
pub struct Work {
    pub session: Session,
    pub branch: String,
    /// the hours are shared evenly between these
    pub repos: Vec<String>,
}

impl Work {
    pub fn author(&self) -> Author {
        let commit = &self.session.clock_out.commit;
        Author {
            name: commit.name.clone(),
            email: commit.email.clone(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Report {
    /// ordered by repo, then person, then time
    pub work: Vec<Work>,
    /// reasons the hours may be wrong
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Total {
    /// one value for each column in report.grouping
    pub group: Vec<String>,
    pub sessions: usize,
    pub seconds: f64,
}

impl Total {
    pub fn hours(&self) -> f64 {
        self.seconds / 3600.0
    }
}

impl Report {
    /// Reads every repo in report.repos. Relative paths start at `root`.
    pub fn build(root: &Path, config: &Config, tz: &TimeZone) -> Result<Self> {
        let start = date("repo.start_date", config.repo.start_date.as_deref(), tz)?;
        let end = date("repo.end_date", config.repo.end_date.as_deref(), tz)?;

        let mut report = Self::default();
        for settings in &config.report.repos {
            let repo = Repo::discover(&root.join(expand_home(&settings.gitdir)))?;
            let place = repo.root().display();
            if repo.is_shallow()? {
                report.warnings.push(format!(
                    "{place} is a shallow clone, so sessions are missing. \
                     To get them all, run: git fetch --unshallow"
                ));
            }

            let branches: Vec<Option<&str>> = match &settings.branch[..] {
                [] => vec![None],
                names => names.iter().map(|name| Some(name.as_str())).collect(),
            };
            let filter = Filter {
                start,
                end,
                errant: settings.errant_clocks.clone(),
                case_sensitive: settings.case_sensitive,
            };
            // a commit on several branches counts for the first one listed
            let mut seen = HashSet::new();
            let mut branch_of = BTreeMap::new();
            let mut commits = Vec::new();
            for branch in branches {
                for commit in repo.commits(branch)? {
                    if seen.insert(commit.hash.clone()) {
                        branch_of.insert(commit.hash.clone(), branch.unwrap_or_default());
                        commits.push(commit);
                    }
                }
            }

            let mut people: BTreeMap<Vec<String>, Vec<Clock>> = BTreeMap::new();
            for clock in filter.clocks(commits)? {
                let author = Author {
                    name: clock.commit.name.clone(),
                    email: clock.commit.email.clone(),
                };
                let person = identity(&author, &config.commit.identity);
                people.entry(person).or_default().push(clock);
            }

            let ignore = settings.ignore_pattern()?;
            let repos = match &settings.name[..] {
                [] => vec![String::new()],
                names => names.to_vec(),
            };
            for (person, clocks) in people {
                let person = person.join(", ");
                let paired = pair(&clocks, ignore.as_ref(), settings.case_sensitive);
                let counts = format!(
                    "{person} has {} clock-ins and {} clock-outs in {place}",
                    paired.clock_ins, paired.clock_outs
                );
                if settings.match_logs && paired.clock_ins != paired.clock_outs {
                    return Err(Error::History(counts));
                }
                if paired.is_mismatched() {
                    report.warnings.push(format!(
                        "{counts}, so sessions may be paired wrongly. \
                         List commits to skip in repo.errant_clocks"
                    ));
                }
                for session in paired.sessions {
                    if session.seconds() < 0 {
                        report.warnings.push(format!(
                            "a session of {person} ends before it starts: {} to {}",
                            session.clock_in.commit.hash, session.clock_out.commit.hash
                        ));
                    }
                    report.work.push(Work {
                        branch: branch_of[&session.clock_out.commit.hash].to_string(),
                        repos: repos.clone(),
                        session,
                    });
                }
            }
        }
        Ok(report)
    }

    /// Adds up the sessions in each group, ordered by group
    pub fn totals(&self, grouping: &[Column]) -> Vec<Total> {
        let mut totals: BTreeMap<Vec<String>, (usize, f64)> = BTreeMap::new();
        for work in &self.work {
            let author = work.author();
            for repo in &work.repos {
                let group = grouping
                    .iter()
                    .map(|column| match column {
                        Column::Repo => repo.clone(),
                        Column::Branch => work.branch.clone(),
                        Column::Name => author.name.clone(),
                        Column::Email => author.email.clone(),
                    })
                    .collect();
                let (sessions, seconds) = totals.entry(group).or_default();
                *sessions += 1;
                *seconds += work.session.seconds() as f64 / work.repos.len() as f64;
            }
        }
        totals
            .into_iter()
            .map(|(group, (sessions, seconds))| Total {
                group,
                sessions,
                seconds,
            })
            .collect()
    }

    /// Saves the sessions as csv, in the same columns as the Python version.
    /// Returns the file's path, or None if there is nothing to save.
    pub fn save(&self, prefix: &Path, tz: &TimeZone) -> Result<Option<PathBuf>> {
        let (Some(first), Some(last)) = (self.work.first(), self.work.last()) else {
            return Ok(None);
        };
        let stamp = |seconds| zoned(seconds, tz).strftime("%Y%m%d-%H%M%S").to_string();
        let mut path = prefix.as_os_str().to_owned();
        path.push(format!(
            "-total-{}_to_{}.csv",
            stamp(first.session.clock_in.time),
            stamp(last.session.clock_out.time)
        ));
        let path = PathBuf::from(path);
        self.write_csv(&path, tz).map_err(|error| Error::Io {
            path: path.display().to_string(),
            source: error.into(),
        })?;
        Ok(Some(path))
    }

    fn write_csv(&self, path: &Path, tz: &TimeZone) -> csv::Result<()> {
        let mut file = csv::Writer::from_path(path)?;
        file.write_record([
            "",
            "TimeIn",
            "LogIn",
            "TimeOut",
            "LogOut",
            "name",
            "email",
            "branch",
            "repo",
            "TimeDelta",
            "Hours",
        ])?;
        for work in &self.work {
            let session = &work.session;
            let author = work.author();
            file.write_record([
                session.index.to_string(),
                format_time(session.clock_in.time, tz),
                session.clock_in.commit.message.clone(),
                format_time(session.clock_out.time, tz),
                session.clock_out.commit.message.clone(),
                author.name,
                author.email,
                work.branch.clone(),
                work.repos.join(", "),
                format_duration(session.seconds()),
                format!("{:?}", session.seconds() as f64 / 3600.0),
            ])?;
        }
        file.flush()?;
        Ok(())
    }
}

fn date(setting: &str, text: Option<&str>, tz: &TimeZone) -> Result<Option<i64>> {
    text.map(|text| {
        parse_date(text, tz)
            .map(|time| time.as_second())
            .ok_or_else(|| {
                Error::Config(format!(
                    "{setting}: could not read \"{text}\" as a date. Try 2020-01-31"
                ))
            })
    })
    .transpose()
}

fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => std::env::home_dir()
            .map(|home| home.join(rest.trim_start_matches('/')))
            .unwrap_or_else(|| path.into()),
        _ => path.into(),
    }
}
