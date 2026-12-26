//! The two reader checks in tools/source-scans share this same inventory.
mod inventory;
use inventory::{
    OWN,
    Why::{Notices, Refuses},
    code, function, is_word, name, read, sources,
};
use std::collections::BTreeSet;
use std::path::Path;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
}

/// Who reads the queue that the main Store has of a session.
const STORED: &[(&str, &str)] = &[
    // A child that never started, whose actor does not retire it.
    ("components/store/src/store/session_trash.rs", "SELECT"),
    // Counts for a person who settles what a start left out. No text.
    ("components/store/src/store/session_marks/hold.rs", "SELECT"),
    (
        "components/store/src/store/session_marks/settle.rs",
        "SELECT",
    ),
    // Notices of a session at a start, which move with the leases.
    (
        "components/server-runtime/src/server/managed_calls/notice_delivery.rs",
        "session.queue",
    ),
    // Reminders that a start takes back, before the Hub has the session.
    (
        "components/server-runtime/src/server/startup_restore.rs",
        "session.queue",
    ),
];

#[test]
fn every_command_of_the_hub_refuses_the_session_of_an_actor() {
    let mut refuse = BTreeSet::new();
    let mut files = vec![root().join("src/core.rs")];
    sources(&root().join("src/core"), &mut files);
    for path in files {
        let mut current = String::new();
        for line in read(&path).lines() {
            if let Some(name) = function(line) {
                name.clone_into(&mut current);
            } else if line.contains("refuses_actor(") {
                refuse.insert((name(&path), current.clone()));
            }
        }
    }
    for (file, why, names) in OWN {
        // The wake of a queued notice refuses too, until notices move.
        if matches!(why, Notices) {
            continue;
        }
        for wanted in names.split_whitespace() {
            let refuses = refuse.contains(&(file.to_string(), wanted.to_owned()));
            assert_eq!(refuses, matches!(why, Refuses), "{wanted} of {file}");
        }
    }
}

#[test]
fn every_reader_of_the_stored_queue_is_known() {
    let mut files = Vec::new();
    for part in std::fs::read_dir(root().join("components")).unwrap() {
        let part = part.unwrap().path();
        let name = part.file_name().unwrap().to_str().unwrap();
        if name.starts_with("server") || name == "store" {
            sources(&part.join("src"), &mut files);
        }
    }
    let mut found = BTreeSet::new();
    for path in files {
        let file = name(&path);
        if file.contains("test") {
            continue;
        }
        let source = read(&path);
        for line in code(&source) {
            let selects = (line.split_once("SELECT ")).is_some_and(|(_, rest)| {
                let columns = rest.split(" FROM ").next().unwrap();
                columns.split(|c| !is_word(c)).any(|word| word == "queue")
            });
            if selects {
                found.insert((file.clone(), "SELECT"));
            }
            if line.contains("session.queue") && !line.contains('"') && !line.contains("//") {
                found.insert((file.clone(), "session.queue"));
            }
        }
    }
    let known: BTreeSet<_> = (STORED.iter())
        .map(|(file, how)| (file.to_string(), *how))
        .collect();
    assert_eq!(found, known);
}
