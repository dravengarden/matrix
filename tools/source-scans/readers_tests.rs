//! Nobody may take a session for idle because the Hub's own queue of it is
//! empty: its actor has the prompts (`chg-n24pzc-hub-sunset`).
//!
//! `Hub::waiting` and its neighbours in `hub_actor_sessions.rs` answer for both
//! kinds of session. This test finds every other function that looks at the
//! Hub's own queue, drafts, pause or slot. A new one either asks them, or says
//! here why it means the Hub's own rows.
use super::root;
use std::collections::{BTreeMap, BTreeSet};
#[path = "../../components/server-runtime/src/server/session_actor/readers_tests/inventory.rs"]
mod inventory;
use inventory::{OWN, Why::Asks, code, function, is_word, name, read, sources};

const FIELDS: [&str; 5] = [
    ".queue",
    ".drafts",
    ".paused",
    ".in_flight",
    ".dispatch_pending",
];

/// Whether the line looks at one of the fields itself, and not at what
/// `Hub::waiting` or an actor's view says.
fn looks(line: &str) -> bool {
    FIELDS.iter().any(|field| {
        line.match_indices(field).any(|(at, _)| {
            let (before, after) = (&line[..at], &line[at + field.len()..]);
            let owner = before.rsplit(|c| !is_word(c)).next().unwrap();
            let asked = matches!(owner, "waits" | "view")
                || (before.rsplit_once(".waiting("))
                    .is_some_and(|(_, given)| given.ends_with(')') && !given.contains(' '));
            !asked && !after.starts_with(|c: char| is_word(c) || c == '(')
        })
    })
}

/// The functions of the Hub that look at the fields, by file.
fn found() -> BTreeSet<(String, String)> {
    let mut files = vec![root().join("src/core.rs")];
    sources(&root().join("src/core"), &mut files);
    let mut found = BTreeSet::new();
    for path in files {
        let file = name(&path);
        if file.contains("test") {
            continue;
        }
        let source = read(&path);
        let mut current = String::new();
        for line in code(&source) {
            if let Some(name) = function(line) {
                name.clone_into(&mut current);
            }
            if !line.trim_start().starts_with("//") && looks(line) {
                found.insert((file.clone(), current.clone()));
            }
        }
    }
    found
}

#[test]
fn every_reader_of_the_hubs_queue_knows_of_the_actors() {
    let mut listed = BTreeMap::new();
    for (file, why, names) in OWN {
        for name in names.split_whitespace() {
            let before = listed.insert((file.to_string(), name.to_owned()), why);
            assert!(before.is_none(), "{name} of {file} is listed twice");
        }
    }
    let found = found();
    let new: Vec<_> = (found.iter())
        .filter(|reader| !listed.contains_key(*reader))
        .collect();
    assert!(
        new.is_empty(),
        "These look at the Hub's own queue, drafts, pause or slot of a session: {new:#?}\n\
         They see nothing of a session whose actor has the queue. Ask `Hub::waiting`, \
         `has_in_queue` or their neighbours, or list the function in {} with the reason.",
        file!(),
    );
    let gone: Vec<_> = (listed.iter())
        .filter(|(reader, _)| !found.contains(*reader))
        .collect();
    assert!(
        gone.is_empty(),
        "No longer there, or they ask now: {gone:#?}"
    );
}

#[test]
fn whoever_answers_for_an_actor_asks_for_its_view() {
    let asks = [
        "waiting(",
        "actor_view(",
        "is_actor_session(",
        "actor_queues(",
        "actor_parks(",
        "actor_drafts(",
        "views",
        "actor_has_rows(",
        "shown_rows(",
        // By the function of the same name beside it.
        "can_auto_trash_startup_failure(session)",
        "broadcast_session(",
    ];
    for (file, why, names) in OWN {
        if !matches!(why, Asks) {
            continue;
        }
        let source = read(&root().join(file));
        for wanted in names.split_whitespace() {
            let mut inside = false;
            let answers = source.lines().any(|line| {
                if let Some(name) = function(line) {
                    inside = name == wanted;
                }
                inside && asks.iter().any(|ask| line.contains(ask))
            });
            assert!(answers, "{wanted} of {file}");
        }
    }
}
