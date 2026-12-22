//! Compares reports with the Python version's, session by session.
//!
//! Needs the Python version installed, and the path of its hourly-report:
//!
//!     HOURLY_REPORT=$(which hourly-report) cargo test --test python

use std::path::Path;
use std::process::Command;

fn csv(program: &str, args: &[&str]) -> (String, String) {
    let folder = tempfile::tempdir().unwrap();
    let output = Command::new(program)
        .args(args)
        .arg(format!("report.filename={}/sheet", folder.path().display()))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")))
        .env("TZ", "UTC")
        .output()
        .unwrap();
    assert!(output.status.success(), "{program} {args:?}: {output:?}");
    let file = std::fs::read_dir(folder.path())
        .unwrap()
        .next()
        .expect("a csv file was saved")
        .unwrap();
    let name = file.file_name().into_string().unwrap();
    (name, std::fs::read_to_string(file.path()).unwrap())
}

#[test]
fn sessions_match_the_python_version() {
    let Some(python) = std::env::var("HOURLY_REPORT").ok() else {
        eprintln!("skipped: HOURLY_REPORT is not set");
        return;
    };
    for args in [
        &[][..],
        &["repo.ignore=null"],
        &["repo.start_date=2018-10-21", "repo.end_date=Mar 10, 2019"],
        &["repo.case_sensitive=True", "commit.identity=[name,email]"],
    ] {
        let expected = csv(&python, &[&["vis=null"], args].concat());
        let actual = csv(
            env!("CARGO_BIN_EXE_hourly"),
            &[&["report", "vis=null"], args].concat(),
        );
        assert_eq!(actual, expected, "{args:?}");
    }
}
