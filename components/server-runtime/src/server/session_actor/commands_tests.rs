//! Every command that a client can give to a session has a row in the table
//! "Commands per Provider" of the design, so that none is forgotten when the
//! first session moves (`chg-n24pzc-hub-sunset`).
use std::collections::BTreeSet;

use super::moving::RUNS_IN_THE_HUB;
use crate::agent_api::control::OPERATIONS;

/// Read when the test runs, so that an edit of the design compiles nothing.
const SPEC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../specs/changes/chg-n24pzc-hub-sunset/spec.md"
);
const CORE: &str = include_str!("../../../../../src/core.rs");

fn snake(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// The variants of `Inbound`, as the wire names them.
fn socket_commands() -> BTreeSet<String> {
    let body = CORE.split_once("pub enum Inbound {").unwrap().1;
    let body = body.split_once("\n}").unwrap().0;
    let variant = |line: &str| {
        let line = line.strip_prefix("    ")?;
        let end = line.find(|c: char| !c.is_ascii_alphanumeric())?;
        line.starts_with(|c: char| c.is_ascii_uppercase())
            .then(|| snake(&line[..end]))
    };
    body.lines().filter_map(variant).collect()
}

fn agent_operations() -> impl Iterator<Item = String> {
    let of_a_session = |name: &str| {
        ["sessions.", "queue.", "drafts.", "tools.session"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
    };
    OPERATIONS
        .iter()
        .filter(move |operation| operation.write && of_a_session(operation.name))
        .map(|operation| operation.name.to_owned())
}

/// Commands of Slice 5 that work on the actor, moved here from
/// [`RUNS_IN_THE_HUB`].
const ON_THE_ACTOR: &[&str] = &[
    "reset_session",
    "sessions.reset",
    "sessions.reload",
    "rename_session",
    "sessions.rename",
    "set_config_option",
    "sessions.configure",
    "sessions.config_revert_restore",
    "sessions.update_policy",
    "sessions.context_rollover_set",
    "tools.session_set",
    "sync",
    "schedule_draft",
    "unschedule_draft",
    "drafts.schedule",
    "drafts.unschedule",
    "sessions.fork",
    "sessions.duplicate",
    "sessions.context_set",
];

/// The commands of the table, each with its slice.
fn design() -> Vec<(String, String)> {
    let design = std::fs::read_to_string(SPEC).unwrap();
    let section = design.split_once("#### Commands per Provider").unwrap().1;
    let section = section.split_once("\n#### ").unwrap().0;
    let mut listed = Vec::new();
    for row in section.lines().filter(|line| line.starts_with("| `")) {
        let cells: Vec<_> = row.split('|').map(str::trim).collect();
        assert!(
            matches!(cells[2], "1" | "2" | "3" | "4" | "5" | "Outside"),
            "{row}"
        );
        let names = cells[1].split(", ").map(|name| name.trim_matches('`'));
        listed.extend(names.map(|name| (name.to_owned(), cells[2].to_owned())));
    }
    listed
}

#[test]
fn a_command_that_the_actor_cannot_do_runs_in_the_hub() {
    let design = design();
    let slice = design.iter().filter(|(_, slice)| slice == "5");
    let mut slice: Vec<_> = slice.map(|(name, _)| name.as_str()).collect();
    let mut known = [RUNS_IN_THE_HUB, ON_THE_ACTOR].concat();
    slice.sort_unstable();
    known.sort_unstable();
    assert_eq!(slice, known, "each one once, in one of the two lists");
}

#[test]
fn every_command_of_a_session_is_in_the_design() {
    let listed = design();
    let table: BTreeSet<_> = listed.iter().map(|(name, _)| name.clone()).collect();
    assert_eq!(table.len(), listed.len(), "a command is listed twice");
    let mut commands = socket_commands();
    assert!(commands.contains("submit") && commands.contains("reorder_drafts"));
    commands.extend(agent_operations());
    assert_eq!(table, commands);
}
