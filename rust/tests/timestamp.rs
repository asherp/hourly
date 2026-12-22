//! Timestamps clock-ins with a calendar server that runs in the test.
//!
//! One test swaps proofs with the Python version, if HOURLY_REPORT is the path
//! of its hourly-report. See tests/python.rs.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use common::{Project, isolated};

/// Refuses connections
const NO_CALENDAR: &str = "http://127.0.0.1:1";

const TAG_PENDING: [u8; 8] = [0x83, 0xdf, 0xe3, 0x0d, 0x2e, 0xf9, 0x0c, 0x8e];
const TAG_BITCOIN: [u8; 8] = [0x05, 0x88, 0x96, 0x0d, 0x73, 0xd7, 0x19, 0x01];

#[derive(Default)]
struct State {
    /// hashes sent to the calendar, in hex
    received: Vec<String>,
    /// whether they are in block 800000 yet
    confirmed: bool,
}

struct Calendar {
    url: String,
    state: Arc<Mutex<State>>,
}

impl Calendar {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let calendar = Self {
            url: url.clone(),
            state: state.clone(),
        };
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                answer(stream, &url, &state);
            }
        });
        calendar
    }

    fn confirm(&self) {
        self.state.lock().unwrap().confirmed = true;
    }
}

fn answer(stream: TcpStream, url: &str, state: &Mutex<State>) {
    let mut reader = BufReader::new(&stream);
    let mut request = String::new();
    reader.read_line(&mut request).unwrap();
    let mut length = 0;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let header = header.trim().to_ascii_lowercase();
        if header.is_empty() {
            break;
        }
        if let Some(value) = header.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();

    let mut state = state.lock().unwrap();
    let path = request.split(' ').nth(1).unwrap();
    let reply = if request.starts_with("POST") && path == "/digest" {
        state
            .received
            .push(body.iter().map(|byte| format!("{byte:02x}")).collect());
        let length = url.len() as u8;
        let payload = [&[length], url.as_bytes()].concat();
        Some([&[0], &TAG_PENDING[..], &[length + 1], &payload].concat())
    } else {
        let hash = path.strip_prefix("/timestamp/").unwrap();
        let found = state.confirmed && state.received.iter().any(|sent| sent == hash);
        // 800000 as a varuint
        found.then(|| [&[0], &TAG_BITCOIN[..], &[3, 0x80, 0xea, 0x30]].concat())
    };
    let (status, body) = match reply {
        Some(body) => ("200 OK", body),
        None => ("404 Not Found", Vec::new()),
    };
    let length = body.len();
    let head =
        format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
    (&stream)
        .write_all(&[head.as_bytes(), &body].concat())
        .unwrap();
}

fn enable(project: &Project, calendars: &[&str]) {
    let calendars = calendars.join(", ");
    project.write(
        "hourly.yaml",
        &format!("timestamp:\n  enabled: true\n  timeout: 5\n  calendars: [{calendars}]\n"),
    );
}

fn hash(project: &Project, revision: &str) -> String {
    project.git(&["rev-parse", revision]).trim().to_string()
}

#[test]
fn proofs_are_kept_in_the_repo_and_completed_later() {
    let project = Project::empty();
    let calendar = Calendar::start();
    // one calendar is enough
    enable(&project, &[NO_CALENDAR, &calendar.url]);

    let output = project.succeeds(&["in"]);
    let clock_in = hash(&project, "HEAD~1");
    let short = &clock_in[..7];
    let file = format!(".hourly/timestamps/{clock_in}.ots");
    assert!(output.contains(&format!("timestamped {short}")), "{output}");
    assert_eq!(
        project.messages(),
        ["clock-in", &format!("timestamp {short}")]
    );
    assert_eq!(project.git(&["ls-files", ".hourly"]).trim(), file);

    // the proof's own commit doesn't change whether you are clocked in
    assert!(project.fails(&["in"]).contains("still clocked in"));

    let list = project.succeeds(&["timestamp"]);
    assert_eq!(list, format!("{short}  pending  clock-in\n"));
    assert_eq!(project.messages().len(), 2); // nothing changed, so nothing to commit

    // something else is staged, and must stay out of the proof's commit
    project.write("draft.txt", "not ready");
    project.git(&["add", "draft.txt"]);
    calendar.confirm();
    let list = project.succeeds(&["timestamp"]);
    assert_eq!(
        list,
        format!("{short}  in Bitcoin block 800000  clock-in\n")
    );
    assert_eq!(project.messages()[2], "timestamp upgrade");
    let changed = project.git(&["show", "--name-only", "--format="]);
    assert_eq!(changed.trim(), file);
    let staged = project.git(&["diff", "--cached", "--name-only"]);
    assert_eq!(staged.trim(), "draft.txt");
}

#[test]
fn the_clock_works_without_calendars() {
    let project = Project::empty();
    enable(&project, &[NO_CALENDAR]);
    let output = project.hourly(&["in"]);
    assert!(output.status.success());
    let warning = String::from_utf8(output.stderr).unwrap();
    assert!(
        warning.contains("recorded, but not timestamped"),
        "{warning}"
    );
    assert_eq!(project.messages(), ["clock-in"]);
    assert!(!project.path.join(".hourly").exists());
    assert!(project.succeeds(&["timestamp"]).contains("no timestamps"));
}

#[test]
fn calendars_that_only_a_proof_names_are_not_contacted() {
    let project = Project::empty();
    let calendar = Calendar::start();
    enable(&project, &[&calendar.url]);
    project.succeeds(&["in"]);
    calendar.confirm();
    enable(&project, &[NO_CALENDAR]);
    assert!(project.succeeds(&["timestamp"]).contains("pending"));
}

#[test]
fn proofs_that_do_not_fit_are_reported() {
    let project = Project::empty();
    let calendar = Calendar::start();
    enable(&project, &[&calendar.url]);
    project.commit("first", "2026-01-05T09:00:00+0000");
    project.succeeds(&["in"]);
    let proofs = project.path.join(".hourly/timestamps");
    let proof = |name: &str| proofs.join(format!("{name}.ots"));
    let clock_in = proof(&hash(&project, "HEAD~1"));
    std::fs::copy(&clock_in, proof(&hash(&project, "HEAD~2"))).unwrap();
    std::fs::copy(&clock_in, proof("--help")).unwrap();
    std::fs::write(&clock_in, "broken").unwrap();

    let list = project.succeeds(&["timestamp"]);
    assert!(
        list.contains("proof does not match the commit: first"),
        "{list}"
    );
    assert!(list.contains("commit not found"), "{list}");
    assert!(list.contains("unreadable: not an .ots file"), "{list}");
}

#[test]
fn proofs_work_in_both_versions() {
    let Some(python) = std::env::var_os("HOURLY_REPORT") else {
        eprintln!("skipped: HOURLY_REPORT is not set");
        return;
    };
    let project = Project::empty();
    project.commit("first", "2026-01-05T09:00:00+0000");
    let calendar = Calendar::start();
    enable(&project, &[&calendar.url]);
    let python = |command: &str| {
        let program = Path::new(&python).with_file_name(command);
        let output = isolated(&mut Command::new(program), &project.path);
        assert!(output.status.success(), "{command}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let sorted = |list: &str| {
        let mut lines: Vec<String> = list.lines().map(String::from).collect();
        lines.sort();
        lines
    };

    project.succeeds(&["in"]);
    assert!(python("hourly-out").contains("timestamped"));
    let pending = project.succeeds(&["timestamp"]);
    assert_eq!(pending.matches("pending").count(), 2, "{pending}");
    assert_eq!(sorted(&python("hourly-timestamp")), sorted(&pending));

    // Python completes both, including the one made here
    calendar.confirm();
    let done = python("hourly-timestamp");
    assert_eq!(done.matches("block 800000").count(), 2, "{done}");
    assert_eq!(sorted(&project.succeeds(&["timestamp"])), sorted(&done));

    // and the other way around
    python("hourly-in");
    project.succeeds(&["timestamp"]);
    let done = python("hourly-timestamp");
    assert_eq!(done.matches("block 800000").count(), 3, "{done}");
    let messages = project.messages();
    let upgrades = messages.iter().filter(|text| *text == "timestamp upgrade");
    assert_eq!(upgrades.count(), 2);
}
