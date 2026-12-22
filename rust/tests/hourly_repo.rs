//! Checks the report on hourly's own history.

use std::path::Path;

use hourly::clock::{Filter, pair};
use hourly::git::Repo;
use regex::Regex;

/// so that new work on hourly doesn't change the expected hours
const LAST_COMMIT: &str = "3da8f9c";
const ERRANT_CLOCK: &str = "d9ec537b36475b565df6b28d0cab6edc3a89f2da";

#[test]
fn hours_match_the_python_version() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo = Repo::discover(folder).unwrap();
    if repo.is_shallow().unwrap() {
        eprintln!("skipped: needs hourly's full git history");
        return;
    }
    let filter = Filter {
        errant: vec![ERRANT_CLOCK.into()],
        ..Filter::default()
    };
    let clocks = filter
        .clocks(repo.commits(Some(LAST_COMMIT)).unwrap())
        .unwrap();

    // the same numbers as in the Python version's tests/test_hourly.py
    let all = pair(&clocks, None, false).sessions;
    let seconds: i64 = all.iter().map(|session| session.seconds()).sum();
    assert_eq!(all.len(), 118);
    assert_eq!(format!("{:.2}", seconds as f64 / 3600.0), "115.54");

    let ignore = Regex::new("pro bono").unwrap();
    assert_eq!(pair(&clocks, Some(&ignore), false).sessions.len(), 117);
}
