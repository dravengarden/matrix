//! Every condition that holds a prompt in the Hub has a row in the table "What
//! holds a prompt" of the design, with its place in the actor and a test
//! (`chg-n24pzc-hub-sunset`).
//!
//! No program can find a new condition by itself. So this test keeps a
//! fingerprint of each function that holds prompts, and a list of the places
//! where one can start its way. After a change to them: read the change, add
//! or correct the row in the design, then put the new fingerprint here.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const SPEC: &str = "specs/changes/chg-n24pzc-hub-sunset/spec.md";

/// Rows of the table, file, function and fingerprint. Functions of one name in
/// one file count as one. Comments and formatting do not count.
#[rustfmt::skip]
const HOLDS: &[(&str, &str, &str, &str)] = &[
    ("H14, H15, H46", "src/core.rs", "context_allows_dispatch", "fe1f8961da30"),
    ("H1 to H8", "src/core/hub_queue.rs", "gate", "8cfd121bcc6d"),
    ("H9 to H11, H47", "src/core/hub_queue.rs", "queue_facts", "a07252553104"),
    ("H9 to H15, H47", "src/core/hub_queue.rs", "drain_decision", "d6d94d75db7a"),
    ("H9 to H15, H47, H48", "src/core/hub_queue.rs", "head_decision", "6a7be363e490"),
    ("H1, H16, H21, H45, H48", "src/core/hub_queue.rs", "drain_head_inner", "eefd0c1b88e3"),
    ("H4, H7, H14, H47", "src/core/hub_queue.rs", "dispatch_interrupt_once", "f6507c15e18b"),
    ("H1 to H9, H47", "src/core/hub_queue/submit.rs", "placement", "354ee167442a"),
    ("H16", "src/core/hub_queue/automatic_restart.rs", "unasked", "d810ea6b6cdd"),
    ("H16", "src/core/hub_queue/automatic_restart.rs", "start_unasked", "eefa36425186"),
    ("H16", "src/core/hub_queue/automatic_restart.rs", "refuses_start", "2611cf38815c"),
    ("H16", "src/core/hub_queue/automatic_restart.rs", "refuses_send_now", "52070176f4a9"),
    ("H18", "src/core/hub_queue/drafts.rs", "fire_scheduled_draft_at", "573c1a28b5fa"),
    ("H12, H16, H17, H48", "src/core/hub_queue/submit.rs", "wake_queued_call_notice", "3d610d125727"),
    ("H48", "src/core/hub_queue/refused_notices.rs", "wait_after", "77168bcf5001"),
    ("H48", "src/core/hub_queue/refused_notices.rs", "note_notice_refused", "df3e2dcd54f0"),
    ("H48", "src/core/hub_queue/refused_notices.rs", "refused_notice_stays", "674ca3953cf3"),
    ("H48", "src/core/hub_queue/refused_notices.rs", "begin_waits_again", "175d27205cd5"),
    ("H48", "src/core/hub_queue/refused_notices.rs", "session_changed_for_notices", "0415f2223ea4"),
    ("H48", "src/core/hub_queue/explicit_intent.rs", "keep_for_person", "2c742eeee8cd"),
    ("H48", "src/core/hub_queue/refused_notices.rs", "pass_refused_notices", "e9b2399b89f1"),
    ("H20", "src/core/hub_superagent.rs", "dispatch_superagent_once", "4921da012caf"),
    ("H14", "src/session_context.rs", "allows_dispatch", "52c1838acbb8"),
    ("H38", "src/session_context.rs", "waits_for_agent", "9d1c9d4f943d"),
    ("H49", "src/core/account_queue.rs", "ask_to_leave", "595b28b617ea"),
    ("H49", "components/server-runtime/src/server/background_jobs/dispatch.rs", "dispatch_in_queue", "45f1353c0ba4"),
    ("H21, H22, H49", "components/server-runtime/src/server/background_jobs/dispatch.rs", "run_dispatcher", "49e17fdbc7ed"),
    ("H21, H22", "components/server-runtime/src/server/background_jobs/dispatch.rs", "dispatch_in_places", "c22a05563d94"),
    ("H29 to H31", "components/server-runtime/src/server/background_jobs/dispatch.rs", "dispatch_one", "50a11963afda"),
    ("H26, H30, H32, H33", "components/server-runtime/src/server/background_jobs/dispatch.rs", "prepare_dispatch_preflight", "f460afdea65a"),
    ("H29 to H44", "components/server-runtime/src/server/background_jobs/dispatch.rs", "dispatch_admitted", "d7e0c2c6688b"),
    ("H37", "components/server-runtime/src/server/background_jobs/dispatch.rs", "dispatch_with_p10_guard", "31893b2c5a6f"),
    ("H35", "components/server-runtime/src/server/background_jobs/dispatch.rs", "record_dispatch_provenance_in", "153a1869a189"),
    ("H27, H31, H34, H38", "components/server-runtime/src/server/background_jobs/dispatch.rs", "notice_preflight_gate", "e10c83e1efa3"),
    ("H27, H31, H38", "components/server-runtime/src/server/background_jobs/dispatch.rs", "check_sync_dispatch_gates_locked", "9aeec3827368"),
    ("H27, H31, H38", "components/server-runtime/src/server/background_jobs/dispatch.rs", "send_under_dispatch_fence", "328ead221282"),
    ("H21 to H44", "components/server-runtime/src/server/background_jobs/dispatch.rs", "retain_failed_dispatch", "9ddc88cf4ec6"),
    ("H30", "components/server-runtime/src/server/agents/policy/dispatch.rs", "admit_dispatch", "daa00c732704"),
    ("H32", "components/server-runtime/src/server/execution/recovery.rs", "preflight", "02a2143bb238"),
    ("H26", "components/server-runtime/src/server/workspace_preparation.rs", "resume", "d0e4e0a5432d"),
    ("H30", "components/server-runtime/src/server/mcp_bindings/defaults.rs", "verify_required", "095c64e51dd7"),
    ("H33", "components/server-runtime/src/server/session_context.rs", "claim_carrier_in", "68da95dee260"),
    ("H34", "components/server-runtime/src/server/managed_calls/notice_delivery.rs", "before_notice_dispatch_in", "23df3fff77fc"),
    ("H23, H24", "components/server-runtime/src/server/session_maintenance.rs", "resource_block", "904f407ee2a4"),
    ("H24", "components/server-runtime/src/server/session_maintenance.rs", "memory_wait", "f18b5132d24f"),
    ("H24, H25, H31", "components/server-runtime/src/server/session_maintenance.rs", "admit", "6f556b480f62"),
    ("H25, H31", "components/server-runtime/src/server/session_maintenance.rs", "reload_lease", "a7dbdef6c09c"),
    ("H26, H27, H31", "components/server-runtime/src/server/session_maintenance.rs", "retry_blocked", "1b16ac9756f4"),
    ("H28", "components/server-runtime/src/server/session_maintenance.rs", "start_waits", "4af49c6b95cb"),
    ("H1, H9", "components/server-runtime/src/server/session_maintenance.rs", "retries_wait", "dc20c0d4eda0"),
    ("H45", "components/server-runtime/src/server/session_maintenance.rs", "stop_holds", "0489681949be"),
    ("H45", "components/server-runtime/src/server/session_maintenance.rs", "came_back_interrupted", "6d121890f019"),
    ("H45", "components/server-runtime/src/server/session_maintenance.rs", "stopped", "ee6efe37f1e0"),
    ("H45", "src/core/hub_queue/explicit_intent.rs", "returned_dispatch_head", "48bc05a83293"),
    ("H45", "src/core/runtime_reconciliation.rs", "cut_off_by_restart", "fb2746a5e08d"),
    ("H45", "src/core/dispatch_wait.rs", "waits_for_a_person", "9959c8fb9b39"),
    ("H45", "components/session-rules/src/request/wait.rs", "returned_dispatch", "31acd88a0528"),
    ("H45", "components/session-rules/src/restart.rs", "cut_off", "2b1a2d39c6d7"),
    ("H23 to H28, H45", "components/server-runtime/src/server/session_maintenance.rs", "retry_waiting_sessions", "d9dfc0c98ed6"),
    ("H31", "components/server-accounts/src/server/provider_accounts/controls/dispatch.rs", "before_dispatch", "72fee96ea1f7"),
    ("H28", "components/server-accounts/src/server/provider_accounts/controls/claude.rs", "start_wait", "3d95cf965b24"),
    ("H31", "components/server-accounts/src/server/provider_accounts/controls.rs", "unsettled", "97f3f63a5fff"),
    ("H31", "components/server-accounts/src/server/provider_accounts/controls/claude_restore.rs", "restore_open", "a5c2dee6e046"),
    ("H31", "components/server-accounts/src/server/provider_accounts/controls.rs", "gate", "a886d0279da1"),
    ("H28, H31", "components/server-accounts/src/server/provider_accounts/controls.rs", "handoff_refusal", "b419c497fbb3"),
    ("H31", "components/server-accounts/src/server/provider_accounts/controls.rs", "handoff_reason", "c8f51b5fbc3e"),
    ("H31", "components/server-accounts/src/server/provider_accounts/controls.rs", "revival_gate", "d4a38e0a2faf"),
    ("H29, H32, H39 to H41, H44", "src/supervisor.rs", "send_traced_after_execution_recovery", "6760b986876b"),
    ("H29, H39 to H41", "src/supervisor.rs", "check_delivery_readiness", "d10c8ee33464"),
    ("H41", "src/supervisor/runtime_policy.rs", "authorize_prompt_delivery", "c8a39c8d6afd"),
    ("H24, H25", "src/supervisor.rs", "delivery_admission", "71ab72846fbf"),
    ("H3, H26", "src/supervisor/session_lifecycle.rs", "prepare_session_inner", "4b7a7c7c5301"),
    ("H26", "src/supervisor.rs", "refuse_unprepared_workspace", "af2c2cb2c808"),
    ("H3, H26", "src/supervisor/session_lifecycle.rs", "replace_cleared_worker", "c03d227adce7"),
    ("H3, H29, H32", "src/supervisor.rs", "start_session", "4b3deca884e1"),
    ("H31, H46", "src/supervisor/launch_gate.rs", "check_launch_gate", "fc16496bc264"),
    ("H3, H15, H46", "src/supervisor/launch_gate.rs", "refuse_trashed", "dec52f841aed"),
    ("H39", "src/supervisor/session_lifecycle.rs", "should_hold_native_restore_failure", "466aa0b95089"),
    ("H21, H32", "src/remote_runtime.rs", "try_queue", "aaae8cd502ab"),
    ("H44", "src/remote_runtime/prompt_tracking.rs", "admit_and_track_prompt", "8abc579cf06d"),
    ("H43", "src/remote_runtime/account_gate.rs", "subject", "8e7b65bda652"),
    ("H43", "src/remote_runtime/account_gate.rs", "admits", "ad4ff9bb2413"),
    ("H43", "src/remote_runtime/account_gate.rs", "brakes", "a9fcdec9e7a1"),
    ("H24, H28, H43", "components/server-accounts/src/server/provider_accounts/controls/crash_brake.rs", "braked", "50339d6ccb39"),
    ("H28", "components/server-accounts/src/server/provider_accounts/controls/crash_brake.rs", "holds_back", "33bafacd106b"),
    ("H42, H43", "src/remote_runtime/native_admission.rs", "reserve_for_write", "985f63078fac"),
];

/// Where the Hub gives a prompt to the dispatcher, and how often.
const STARTS: &[(&str, usize)] = &[
    ("src/core/hub_in_flight.rs", 1),
    ("src/core/hub_queue.rs", 2),
    ("src/core/hub_queue/drafts.rs", 2),
    ("src/core/hub_queue/submit.rs", 3),
    ("src/core/hub_superagent.rs", 1),
    ("src/core/hub_wrap_up.rs", 2),
];

fn read(path: &str) -> String {
    std::fs::read_to_string(Path::new(ROOT).join(path)).unwrap()
}

fn fingerprint(source: &str, name: &str) -> String {
    let named = |line: &str| {
        let rest = line.split_once(&format!("fn {name}")).map(|(_, rest)| rest);
        rest.is_some_and(|rest| rest.starts_with(['(', '<'])) && !line.trim().starts_with("//")
    };
    let mut text = String::new();
    let mut lines = source.lines();
    while let Some(first) = lines.find(|line| named(line)) {
        let end = format!("{}}}", &first[..first.len() - first.trim_start().len()]);
        for line in std::iter::once(first).chain(lines.by_ref()) {
            if !line.trim().starts_with("//") {
                let code = line.split_once(" //").map_or(line, |(code, _)| code);
                text.extend(code.split_whitespace());
            }
            if line == end {
                break;
            }
        }
    }
    assert!(!text.is_empty(), "{name} is gone or was renamed");
    // A comma that only a wrapped line has.
    for end in [")", "}", "]"] {
        text = text.replace(&format!(",{end}"), end);
    }
    let digest = format!("{:x}", Sha256::digest(text));
    digest[..12].to_owned()
}

#[test]
fn a_changed_hold_of_the_hub_is_looked_at_in_the_design() {
    let mut changed = Vec::new();
    for (rows, path, name, known) in HOLDS {
        let now = fingerprint(&read(path), name);
        if now != *known {
            changed.push(format!(
                "{rows}: `{name}` in {path}\n    \"{known}\" is now \"{now}\"\n"
            ));
        }
    }
    assert!(
        changed.is_empty(),
        "A function that can hold a prompt has changed:\n\n{}\n\
         1. Compare the change with these rows of \"What holds a prompt\" in {SPEC}, and \
         correct them or add a row.\n\
         2. Put the new fingerprint into {}.\n",
        changed.join("\n"),
        file!(),
    );
}

#[test]
fn formatting_and_comments_do_not_change_a_fingerprint() {
    let short = "fn a(b: u8) -> u8 {\n    c(b, 1)\n}\n";
    let long = "/// New.\nfn a(b: u8) -> u8 {\n    // Why.\n    c(\n        b, // it\n        1,\n    )\n}\n";
    assert_eq!(fingerprint(short, "a"), fingerprint(long, "a"));
    let other = short.replace('1', "2");
    assert_ne!(fingerprint(short, "a"), fingerprint(&other, "a"));
}

fn sources(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|it| it == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn no_new_place_gives_a_prompt_to_the_dispatcher() {
    let root = Path::new(ROOT);
    let mut files = Vec::new();
    sources(&root.join("src/core"), &mut files);
    let mut starts = BTreeMap::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let direct = |line: &&str| {
            let line = line.trim();
            !line.starts_with("//")
                && ((line.contains("begin_direct_dispatch(") && !line.contains("fn "))
                    || line == "DispatchReq {")
        };
        let count = text.lines().filter(direct).count();
        if count > 0 {
            let name = file.strip_prefix(root).unwrap().to_str().unwrap();
            starts.insert(name.to_owned(), count);
        }
    }
    let known = STARTS
        .iter()
        .map(|(name, count)| ((*name).to_owned(), *count));
    assert_eq!(
        starts,
        known.collect(),
        "see \"What holds a prompt\" in {SPEC}"
    );
}

#[test]
fn every_hold_names_its_place_and_its_test() {
    let design = read(SPEC);
    let section = design.split_once("#### What holds a prompt").unwrap().1;
    let section = section.split_once("\n#### ").unwrap().0;
    let mut tests = BTreeSet::new();
    let mut rows = 0;
    for row in section.lines().filter(|line| line.starts_with("| H")) {
        rows += 1;
        let cells: Vec<_> = row.split('|').map(str::trim).collect();
        assert!(!cells[2].is_empty() && !cells[3].is_empty(), "{row}");
        assert!(
            matches!(cells[4], "Rules" | "Controller" | "Handler" | "None"),
            "{row}"
        );
        for test in cells[6].split(", ") {
            match test.strip_prefix('`') {
                Some(name) => drop(tests.insert(name.trim_end_matches('`').to_owned())),
                // Not written yet: the slice that brings it.
                None => assert!(test.starts_with("Slice ") && test.contains('`'), "{row}"),
            }
        }
    }
    assert!(rows > 40, "{rows}");
    let mut files = Vec::new();
    for place in [
        "src",
        "components/server-runtime/src",
        "components/server/src",
    ] {
        sources(&Path::new(ROOT).join(place), &mut files);
    }
    sources(
        &Path::new(ROOT).join("components/session-rules"),
        &mut files,
    );
    for file in files {
        let text = std::fs::read_to_string(file).unwrap();
        tests.retain(|name| !text.contains(&format!("fn {name}")));
    }
    assert!(tests.is_empty(), "no such test: {tests:?}");
}
