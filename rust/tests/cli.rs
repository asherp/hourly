//! Runs the hourly command in real git repos.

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

struct Project {
    _folder: TempDir,
    path: PathBuf,
}

impl Project {
    fn empty() -> Self {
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

    fn worked() -> Self {
        let project = Self::empty();
        for (message, date) in SESSIONS {
            project.commit(message, date);
        }
        project
    }

    fn commit(&self, message: &str, date: &str) {
        let date = format!("--date={date}");
        self.git(&["commit", "--quiet", "--allow-empty", &date, "-m", message]);
    }

    fn git(&self, args: &[&str]) -> String {
        let output = isolated(Command::new("git").args(args), &self.path);
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn hourly(&self, args: &[&str]) -> Output {
        self.hourly_in(&self.path, args)
    }

    fn hourly_in(&self, folder: &Path, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_hourly"));
        isolated(command.args(args).env("TZ", "UTC"), folder)
    }

    fn succeeds(&self, args: &[&str]) -> String {
        let output = self.hourly(args);
        assert!(output.status.success(), "hourly {args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn fails(&self, args: &[&str]) -> String {
        let output = self.hourly(args);
        assert!(!output.status.success(), "hourly {args:?}: {output:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    fn write(&self, file: &str, text: &str) {
        std::fs::write(self.path.join(file), text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.path.join(file)).unwrap()
    }

    fn messages(&self) -> Vec<String> {
        let log = self.git(&["log", "--reverse", "--format=%s"]);
        log.lines().map(String::from).collect()
    }
}

/// Runs a command without the settings of whoever is running the tests
fn isolated(command: &mut Command, folder: &Path) -> Output {
    command
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap()
}

#[test]
fn a_work_session() {
    let project = Project::empty();
    project.succeeds(&["in"]);
    assert!(project.fails(&["in"]).contains("You are still clocked in"));

    project.write("code.txt", "done");
    project.git(&["add", "code.txt"]);
    project.succeeds(&["commit.message=fix the clock, again"]);
    assert!(project.git(&["show", "--stat"]).contains("code.txt"));

    // an ordinary commit doesn't change whether you are clocked in
    assert!(project.fails(&["in"]).contains("You are still clocked in"));
    project.succeeds(&["out", "commit.message=done", "commit.tminus=5m"]);
    assert!(project.fails(&["out"]).contains("You already clocked out"));

    assert_eq!(
        project.messages(),
        ["clock-in", "fix the clock, again", "clock-out: T-5m done"]
    );
    let log = project.read("WorkLog.md");
    assert!(log.starts_with("# 20"), "{log}");
    assert!(log.contains(": clock-out: T-5m done\n\n* fix the clock, again\n\n# "));
    assert!(log.ends_with(": clock-in\n\n"));
    assert_eq!(project.git(&["status", "--porcelain"]), "");
}

#[test]
fn clocking_in_from_a_subfolder() {
    let project = Project::empty();
    let subfolder = project.path.join("src");
    std::fs::create_dir(&subfolder).unwrap();
    project.write("hourly.yaml", "work_log:\n  filename: logs/ada.md\n");
    let output = project.hourly_in(&subfolder, &["in"]);
    assert!(output.status.success(), "{output:?}");
    assert!(project.read("logs/ada.md").contains("clock-in"));
}

#[test]
fn someone_elses_clock_is_not_yours() {
    let project = Project::empty();
    project.succeeds(&["in"]);
    project.git(&["config", "user.name", "Grace"]);
    project.git(&["config", "user.email", "grace@example.com"]);
    project.succeeds(&["in"]);
}

#[test]
fn messages_a_report_would_misread_are_refused() {
    let project = Project::empty();
    assert!(project.fails(&["in", "commit.tminus=5"]).contains("T-5"));
    let both = project.fails(&["in", "commit.message=fix clock-out"]);
    assert!(both.contains("counted as both"), "{both}");
    assert!(!project.path.join("WorkLog.md").exists());
}

#[cfg(unix)]
#[test]
fn a_refused_commit_leaves_the_work_log_alone() {
    use std::os::unix::fs::PermissionsExt;
    let project = Project::empty();
    project.succeeds(&["in"]);
    let before = project.read("WorkLog.md");
    let hook = project.path.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho not today >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert!(project.fails(&["out"]).contains("not today"));
    assert_eq!(project.read("WorkLog.md"), before);
}

#[test]
fn reports() {
    let project = Project::worked();
    for (args, expected) in [
        (
            vec![],
            "total: 3 sessions, 0 days 04:30:00, 4.50 hours worked",
        ),
        (
            vec!["repo.ignore=pro bono"],
            "2 sessions, 0 days 03:30:00, 3.50 hours worked",
        ),
        (
            vec!["repo.start_date=Jan 6, 2026", "repo.end_date=Jan 20, 2026"],
            "1 sessions, 0 days 01:00:00, 1.00 hours worked",
        ),
        (
            vec!["report.grouping=[repo]", "repo.name=[a,b]"],
            "b: 3 sessions, 0 days 02:15:00, 2.25 hours worked",
        ),
        (
            vec!["report.grouping=[name,email]"],
            "Ada, ada@example.com: 3 sessions",
        ),
    ] {
        let mut command = vec!["report"];
        command.extend(args);
        let output = project.succeeds(&command);
        assert!(output.contains(expected), "{command:?}: {output}");
    }
    assert!(
        Project::empty()
            .succeeds(&["report"])
            .contains("no sessions found")
    );
}

#[test]
fn unmatched_clocks() {
    let project = Project::worked();
    project.commit("clock-out", "2026-02-03T09:00:00+0000");
    let output = project.hourly(&["report"]);
    let warning = String::from_utf8(output.stderr).unwrap();
    assert!(
        warning.contains("3 clock-ins and 4 clock-outs"),
        "{warning}"
    );
    project.fails(&["report", "repo.match_logs=True"]);
}

#[test]
fn a_report_in_a_fresh_clone() {
    let project = Project::worked();
    project.git(&["checkout", "--quiet", "-b", "dev"]);
    project.commit("clock-in", "2026-03-02T09:00:00+0000");
    project.commit("clock-out", "2026-03-02T10:00:00+0000");
    let source = format!("file://{}", project.path.display());
    project.git(&["clone", "--quiet", &source, "../clone"]);
    project.git(&["clone", "--quiet", "--depth=1", &source, "../shallow"]);

    // only dev has a local copy, and shared commits are counted once
    let clone = project.path.join("../clone");
    let branches = "repo.branch=[master,dev]";
    let output = project.hourly_in(&clone, &["report", branches, "report.grouping=branch"]);
    let output = String::from_utf8(output.stdout).unwrap();
    assert!(output.contains("master: 3 sessions"), "{output}");
    assert!(output.contains("dev: 1 sessions"), "{output}");
    assert!(
        project
            .fails(&["report", "repo.branch=nope"])
            .contains("no branch called nope")
    );

    let output = project.hourly_in(&project.path.join("../shallow"), &["report"]);
    let warning = String::from_utf8(output.stderr).unwrap();
    assert!(warning.contains("shallow clone"), "{warning}");
}

#[test]
fn a_report_across_repos() {
    let project = Project::worked();
    project.write(
        "hourly.yaml",
        "repo:\n  name: here\nreport:\n  grouping: repo\n  repos:\n    - ${repo}\n    - gitdir: ../other\n      name: there\n",
    );
    project.git(&["clone", "--quiet", ".", "../other"]);
    let output = project.succeeds(&["report"]);
    assert!(output.contains("\nhere: 3 sessions"), "{output}");
    assert!(output.contains("\nthere: 3 sessions"), "{output}");
}
