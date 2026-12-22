use std::fmt::Write as _;
use std::io::{ErrorKind, Write as _};
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Result, bail};
use clap::{Args, Parser, Subcommand};
use hourly::clock::Punch;
use hourly::config::Config;
use hourly::git::Repo;
use hourly::report::Report;
use hourly::time::{format_duration, format_time};
use hourly::{punch, report::Work, timestamp};
use jiff::tz::TimeZone;

/// A simple hour tracker for git projects
///
/// Settings come from hourly.yaml at the base of the repo, and can be changed
/// for one command by adding key=value to it.
#[derive(Parser)]
#[command(
    version,
    args_conflicts_with_subcommands = true,
    arg_required_else_help = true
)]
#[command(
    override_usage = "hourly <in|out|report|timestamp> [KEY=VALUE]...\n       hourly commit.message=\"my work\""
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    settings: Settings,
}

#[derive(Subcommand)]
enum Command {
    /// Clock in, with a commit and a work log entry
    In(Settings),
    /// Clock out, along with any staged changes
    Out(Settings),
    /// List your sessions and add up the hours
    Report(Settings),
    /// Complete pending OpenTimestamps proofs, and list them all
    Timestamp(Settings),
}

#[derive(Args)]
struct Settings {
    /// Settings such as commit.message="fix login" or repo.start_date=2026-01-31
    #[arg(value_name = "KEY=VALUE")]
    overrides: Vec<String>,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    let here = Repo::discover(Path::new("."))?;
    let load = |settings: Settings| Config::load(here.root(), &settings.overrides);
    match cli.command {
        Some(Command::In(settings)) => commit(&here, &load(settings)?, Some(Punch::In)),
        Some(Command::Out(settings)) => commit(&here, &load(settings)?, Some(Punch::Out)),
        Some(Command::Report(settings)) => report(&here, &load(settings)?),
        Some(Command::Timestamp(settings)) => timestamps(&here, &load(settings)?),
        None => {
            let config = load(cli.settings)?;
            let punch = match config.commit.clock.as_deref() {
                None => None,
                Some(clock) if clock.eq_ignore_ascii_case("in") => Some(Punch::In),
                Some(clock) if clock.eq_ignore_ascii_case("out") => Some(Punch::Out),
                Some(clock) => bail!("commit.clock must be in or out, not {clock}"),
            };
            commit(&here, &config, punch)
        }
    }
}

fn commit(here: &Repo, config: &Config, punch: Option<Punch>) -> Result<()> {
    let repo = Repo::discover(&here.root().join(&config.repo.gitdir))?;
    let commit = punch::commit(&repo, config, punch)?;
    print(&format!("committed: {}\n", commit.message))?;
    if punch.is_some() && config.timestamp.enabled {
        // failing to timestamp never stops the clock
        match timestamp::stamp_commit(&repo, &config.timestamp, &commit.hash) {
            Ok(()) => print(&format!("timestamped {}\n", timestamp::short(&commit.hash)))?,
            Err(error) => eprintln!("Your time was recorded, but not timestamped: {error}"),
        }
    }
    Ok(())
}

fn timestamps(here: &Repo, config: &Config) -> Result<()> {
    let repo = Repo::discover(&here.root().join(&config.repo.gitdir))?;
    timestamp::upgrade_all(&repo, &config.timestamp)?;
    let proofs = timestamp::list(&repo, &config.timestamp)?;
    if proofs.is_empty() {
        return print(&format!(
            "no timestamps in {}\n",
            config.timestamp.directory
        ));
    }
    let mut text = String::new();
    for proof in proofs {
        writeln!(text, "{proof}")?;
    }
    print(&text)
}

fn report(here: &Repo, config: &Config) -> Result<()> {
    let tz = TimeZone::system();
    let report = Report::build(here.root(), config, &tz)?;
    for warning in &report.warnings {
        eprintln!("warning: {warning}");
    }
    if report.work.is_empty() {
        return print("no sessions found\n");
    }

    let mut text = String::new();
    let mut heading = String::new();
    for work in &report.work {
        let next = title(work);
        if next != heading {
            writeln!(text, "{next}")?;
            heading = next;
        }
        let session = &work.session;
        writeln!(
            text,
            "  {}  {}  {:>7.2}  {}",
            format_time(session.clock_in.time, &tz),
            format_time(session.clock_out.time, &tz),
            session.seconds() as f64 / 3600.0,
            shorten(&session.clock_in.commit.message),
        )?;
    }
    text.push('\n');
    for total in report.totals(&config.report.grouping) {
        let group: Vec<&str> = total
            .group
            .iter()
            .map(String::as_str)
            .filter(|name| !name.is_empty())
            .collect();
        let group = match &group[..] {
            [] => "total".to_string(),
            names => names.join(", "),
        };
        writeln!(
            text,
            "{group}: {} sessions, {}, {:.2} hours worked",
            total.sessions,
            format_duration(total.seconds.round() as i64),
            total.hours()
        )?;
    }
    if let Some(prefix) = &config.report.filename
        && let Some(path) = report.save(&here.root().join(prefix), &tz)?
    {
        writeln!(text, "saved to {}", path.display())?;
    }
    print(&text)
}

/// Who a session is by, and in which repo
fn title(work: &Work) -> String {
    let author = work.author();
    let repo = work.repos.join(", ");
    let separator = if repo.is_empty() { "" } else { ": " };
    format!("{repo}{separator}{} <{}>", author.name, author.email)
}

/// The start of a message's first line
fn shorten(message: &str) -> String {
    const WIDTH: usize = 45;
    let line = message.lines().next().unwrap_or_default();
    if line.chars().count() <= WIDTH {
        return line.to_string();
    }
    let start: String = line.chars().take(WIDTH - 3).collect();
    format!("{}...", start.trim_end())
}

fn print(text: &str) -> Result<()> {
    match std::io::stdout().write_all(text.as_bytes()) {
        // the reader closed early, as in hourly report | head
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(()),
        result => Ok(result?),
    }
}
