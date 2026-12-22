//! A git repo to run the hourly command in.
#![allow(dead_code)] // each test file uses only some of this

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const SESSIONS: [(&str, &str); 6] = [
    ("clock-in", "2026-01-05T09:00:00+0000"),
    ("clock-out", "2026-01-05T11:00:00+0000"),
    ("clock-in: pro bono", "2026-01-06T09:00:00+0000"),
    ("clock-out: pro bono", "2026-01-06T10:00:00+0000"),
    ("clock-in: T-30m", "2026-02-02T09:00:00+0000"),
    ("clock-out", "2026-02-02T10:00:00+0000"),
];

pub struct Project {
    _folder: TempDir,
    pub path: PathBuf,
}

impl Project {
    pub fn empty() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("project");
        std::fs::create_dir(&path).unwrap();
        let project = Self {
            _folder: folder,
            path,
        };
        project.git(&["init", "--quiet", "--initial-branch=master"]);
        project.git(&["config", "user.name", "Ada"]);
        project.git(&["config", "user.email", "ada@example.com"]);
        project
    }

    pub fn worked() -> Self {
        let project = Self::empty();
        for (message, date) in SESSIONS {
            project.commit(message, date);
        }
        project
    }

    pub fn commit(&self, message: &str, date: &str) {
        let date = format!("--date={date}");
        self.git(&["commit", "--quiet", "--allow-empty", &date, "-m", message]);
    }

    pub fn git(&self, args: &[&str]) -> String {
        let output = isolated(Command::new("git").args(args), &self.path);
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    pub fn hourly(&self, args: &[&str]) -> Output {
        self.hourly_in(&self.path, args)
    }

    pub fn hourly_in(&self, folder: &Path, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_hourly"));
        isolated(command.args(args).env("TZ", "UTC"), folder)
    }

    pub fn succeeds(&self, args: &[&str]) -> String {
        let output = self.hourly(args);
        assert!(output.status.success(), "hourly {args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    pub fn fails(&self, args: &[&str]) -> String {
        let output = self.hourly(args);
        assert!(!output.status.success(), "hourly {args:?}: {output:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    pub fn write(&self, file: &str, text: &str) {
        std::fs::write(self.path.join(file), text).unwrap();
    }

    pub fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.path.join(file)).unwrap()
    }

    pub fn messages(&self) -> Vec<String> {
        let log = self.git(&["log", "--reverse", "--format=%s"]);
        log.lines().map(String::from).collect()
    }
}

/// Runs a command without the settings of whoever is running the tests
pub fn isolated(command: &mut Command, folder: &Path) -> Output {
    command
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("NO_PROXY", "127.0.0.1")
        .env("no_proxy", "127.0.0.1")
        .output()
        .unwrap()
}
