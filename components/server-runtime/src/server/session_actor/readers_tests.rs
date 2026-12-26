//! Nobody may take a session for idle because the Hub's own queue of it is
//! empty: its actor has the prompts (`chg-n24pzc-hub-sunset`).
//!
//! `Hub::waiting` and its neighbours in `hub_actor_sessions.rs` answer for both
//! kinds of session. This test finds every other function that looks at the
//! Hub's own queue, drafts, pause or slot. A new one either asks them, or says
//! here why it means the Hub's own rows.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Why a function may look at the Hub's own fields.
#[derive(Clone, Copy, Debug)]
enum Why {
    /// It answers for an actor's session too, or refuses to.
    Asks,
    /// The slot and the dispatch of whatever the Hub hands to a worker, also
    /// for an actor. What waits does not matter to it.
    Slot,
    /// What a dormant session shows of its options for a moment.
    Display,
    /// It fills the Hub's memory from the main Store. The import of a session
    /// takes it from there.
    Restore,
    /// It changes the Hub's rows, and refuses the session of an actor first. What
    /// a client asks goes to the actor instead (`client_commands::actor`).
    Refuses,
    /// Only a function that refuses comes here, or it finds no rows: the Hub has
    /// none of an actor's session.
    Within,
    /// It handles the rows that an actor has shown, not the Hub's own.
    Theirs,
    /// Notices and prompts of calls, by their row. They move with the leases.
    Notices,
    /// The way of a prompt that may be lost, by its row.
    Uncertain,
    /// Clear, fork and handoff, which no actor offers yet.
    Continuation,
    /// Maintenance has the head of an actor's queue from the actor.
    Maintenance,
    /// The Hub's own rows on their way to the main Store. A session may move only
    /// when all of them are stored and no prompt waits for that.
    Stored,
}
use Why::{
    Asks, Continuation, Display, Maintenance, Notices, Refuses, Restore, Slot, Stored, Theirs,
    Uncertain, Within,
};

#[rustfmt::skip]
const OWN: &[(&str, Why, &str)] = &[
    ("src/core.rs", Asks, "session_info"),
    ("src/core.rs", Refuses, "pause_or_resume"),
    ("src/core.rs", Restore, "rearm_scheduled_drafts restore_impl"),
    ("src/core.rs", Slot, "in_flight_prompt_epoch set_status_if_revision"),
    ("src/core/account_queue.rs", Maintenance, "head_may_leave"),
    ("src/core/account_queue.rs", Slot, "turns_beside"),
    ("src/core/dispatch_wait.rs", Maintenance, "returned_head returned_to_wait"),
    ("src/core/hub_actor_rows.rs", Asks, "shown_rows"),
    ("src/core/hub_actor_rows.rs", Theirs, "all all_mut complete shape show_actor_rows actor_rows actor_drafts_for_fork actor_draft actor_waits_only_with actor_offers_next actor_item first_queued actor_queued"),
    ("src/core/hub_actor_evidence.rs", Slot, "holds_slot compare_actor"),
    ("src/core/hub_actor_sessions.rs", Asks, "waiting has_in_queue schedules"),
    ("src/core/hub_actor_settings.rs", Slot, "discard_flight"),
    ("src/core/hub_config.rs", Display, "display_config_options set_dormant_config_choices"),
    ("src/core/hub_dispatch_origin.rs", Asks, "is_cmid_parked_or_fenced"),
    ("src/core/hub_dispatch_origin.rs", Restore, "arm_restored_dispatches"),
    ("src/core/hub_dispatch_origin.rs", Uncertain, "has_pending_echo_for_undelivered take_pending_echo_for_undelivered"),
    ("src/core/hub_in_flight.rs", Slot, "flight settle_flight notice_on_its_way current_in_flight_epoch"),
    ("src/core/hub_in_flight.rs", Within, "durable_queue_snapshot save_pending_locked"),
    ("src/core/hub_in_flight.rs", Uncertain, "admit_durable_in_flight_prompt preview_and_send_undelivered_prompt_salvage commit_undelivered_prompt_salvage"),
    ("src/core/hub_managed_calls.rs", Asks, "has_no_trace_of"),
    ("src/core/hub_managed_calls.rs", Notices, "finish_in_flight_pending_commit discard_managed_prompt queued_managed_calls preview_and_send_undelivered_notice_requeue commit_undelivered_notice_requeue release_rejected_settled_notice_dispatch fallback_undelivered_notice_requeue fallback_undelivered_notice_requeue_rejected preview_and_send_reconcile_notice_requeue"),
    ("src/core/hub_managed_calls/withdrawals.rs", Notices, "apply_or_preview_owner_notice_withdrawal preview_and_send_owner_notice_withdrawal commit_owner_notice_withdrawal queued_row_id_by_cmid remove_queued_by_id_if_cmid queued_call_notices queue_head_call_notice"),
    ("src/core/hub_managed_calls/withdrawals.rs", Uncertain, "preview_park_recovery_notices commit_park_recovery_notices park_recovery_draft recovery_park_known release_parked_dispatch note_lost_draft park_ordinary_recovery_draft retry_recovery_park_write finish_committed_recovery_park"),
    ("src/core/hub_peer_notice.rs", Asks, "keeps_as_draft"),
    ("src/core/hub_peer_notice.rs", Notices, "queue_durable_peer_notice durable_pending_snapshot prepare_durable_peer_notice remove_trusted_queued_by_cmid stranded_reclaim_notice"),
    ("src/core/hub_queue.rs", Restore, "seed_restored_queue_ids"),
    ("src/core/hub_queue.rs", Slot, "gate"),
    ("src/core/hub_queue.rs", Refuses, "drain_head_inner remove_queued remove_queued_by_cmid edit_queued clear_queue promote_queued queued_to_draft reserve_steer_source commit_steer_reservation set_queue_editing_with_token reorder_queue_by reorder_drafts"),
    ("src/core/hub_queue.rs", Within, "queue_facts drain_decision requeue_dispatch_inner take_due_deferred_drafts"),
    ("src/core/hub_queue/automatic_restart.rs", Maintenance, "asked_head"),
    ("src/core/hub_queue/automatic_restart.rs", Within, "only_unasked_rows queue_row lift_hold refuses_send_now"),
    ("src/core/hub_queue/draft_transfers.rs", Refuses, "with_restored_draft reserve_draft_for_transfer stage_atomic_draft_removal stage_atomic_draft_restore snapshot_for_staged_transfer"),
    ("src/core/hub_queue/draft_transfers.rs", Within, "drop commit_durable_draft_transfer"),
    ("src/core/hub_queue/drafts.rs", Refuses, "add_draft_with_origin schedule_draft unschedule_draft fire_scheduled_draft_at edit_draft remove_draft_if_unchanged remove_draft move_draft clear_drafts reserve_recovery_draft_activation activate_draft_with_front activate_all_drafts"),
    ("src/core/hub_queue/drafts.rs", Within, "begin_durable_recovery_draft_activation commit_recovery_draft_activation stage_regular_draft_activation"),
    ("src/core/hub_queue/explicit_intent.rs", Restore, "normalize_explicit_intents"),
    ("src/core/hub_queue/explicit_intent.rs", Refuses, "hold_queued"),
    ("src/core/hub_queue/explicit_intent.rs", Within, "explicit_head head_command end_explicit_intent restore_dispatch_intent held_send_replay retry_held_for_editing edit_resource_wait_locked"),
    ("src/core/hub_queue/explicit_intent.rs", Maintenance, "returned_dispatch_head clear_idle_resource_wait head_for_person"),
    ("src/core/hub_queue/missed_timers.rs", Restore, "keep_automatic keep_missed_timers settle_timers"),
    ("src/core/hub_queue/refused_notices.rs", Within, "forget_refusals_of_gone_notices refused_notice_stays only_refused_notices pass_refused_notices undo_pass"),
    ("src/core/hub_queue/retry.rs", Asks, "plan_retry"),
    ("src/core/hub_queue/returned_cancels.rs", Within, "cancel_steered drop_unsteered settle_restored_cancels"),
    ("src/core/hub_queue/submit.rs", Asks, "is_delivery_proven_in_hub"),
    ("src/core/hub_queue/submit.rs", Refuses, "force_submit_with_provenance withdraw_queued_by_cmid"),
    ("src/core/hub_queue/submit.rs", Within, "prompt_already_accepted_excluding_draft"),
    ("src/core/hub_queue/submit.rs", Notices, "wake_queued_call_notice"),
    ("src/core/hub_queue/turn_lifecycle.rs", Slot, "adopt_worker_pending_prompt"),
    ("src/core/hub_superagent.rs", Asks, "dispatch_superagent_once superagent_dispatch_current"),
    ("src/core/hub_superagent.rs", Slot, "abandon_superagent_prompt"),
    ("src/core/hub_wrap_up.rs", Refuses, "validate_recovery_draft_for_wrap_up wrap_up_queued_row activate_draft_wrap_up front_submit_with_outcome"),
    ("src/core/hub_wrap_up.rs", Asks, "wrap_up_hint_blocked_locked try_enqueue_wrap_up_hint"),
    ("src/core/lost_handoffs.rs", Uncertain, "recovery_draft_stored"),
    ("src/core/session_broadcast.rs", Asks, "derive_session_meta"),
    ("src/core/session_continuation.rs", Continuation, "begin_cancel_handoff commit_cancel_handoff_memory take_sole_queued queued_message has_movable_drafts handoff_queue_cancellable begin_transfer_pending_on_replace begin_restore_drafts_on_cancel_replay commit_transfer_pending_memory begin_cancel_handoff_with_restore commit_cancel_handoff_memory_with_restore"),
    ("src/core/session_continuation.rs", Asks, "copy_drafts_for_fork"),
    ("src/core/session_continuation/fork_start.rs", Asks, "fork_drafts"),
    ("src/core/session_continuation/handoff_work.rs", Continuation, "undelivered_notice_rows"),
    ("src/core/session_continuation/transfer_helpers.rs", Continuation, "plan_movable_drafts plan_movable_queue take_live_drafts_by_ids take_live_queue_by_ids"),
    ("src/core/session_leaving.rs", Stored, "held known look_at_leaving is_same left_for_actor"),
    ("src/core/session_leaving.rs", Restore, "returned_from_actor lift_actor_fence"),
    ("src/core/session_trash.rs", Within, "give_up_trash"),
    ("src/core/session_trash.rs", Asks, "reserve_trash_items_inner"),
    ("src/core/startup_failure.rs", Asks, "can_auto_trash_startup_failure"),
    ("src/core/stored_queue.rs", Asks, "publish_stored_rows queue_resync"),
    ("src/core/stored_queue.rs", Stored, "of has row patch_value note_uncertain undo_refused_edits take_back_unstored stored_queue_and_drafts note_gone"),
];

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

const FIELDS: [&str; 5] = [
    ".queue",
    ".drafts",
    ".paused",
    ".in_flight",
    ".dispatch_pending",
];

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|kind| kind == "rs") {
            found.push(path);
        }
    }
}

fn name(path: &Path) -> String {
    let path = path.strip_prefix(ROOT).unwrap();
    path.to_str().unwrap().to_owned()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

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

fn function(line: &str) -> Option<&str> {
    let (before, rest) = line.split_once("fn ")?;
    let modifiers = before.split_whitespace();
    let declares = |word: &str| word.starts_with("pub") || word == "async" || word == "const";
    if !modifiers
        .into_iter()
        .all(|word| declares(word) || word.ends_with(')') || word == "in")
    {
        return None;
    }
    let end = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

/// The lines of a file without its test modules.
fn code(source: &str) -> Vec<&str> {
    let (mut code, mut test) = (Vec::new(), false);
    let mut lines = source.lines().peekable();
    while let Some(line) = lines.next() {
        if line == "#[cfg(test)]" {
            // An item of its own, up to its last line.
            test = lines.peek().is_some_and(|next| next.ends_with('{'));
        }
        if test {
            test = line != "}";
        } else {
            code.push(line);
        }
    }
    code
}

/// The functions of the Hub that look at the fields, by file.
fn found() -> BTreeSet<(String, String)> {
    let mut files = vec![Path::new(ROOT).join("src/core.rs")];
    sources(&Path::new(ROOT).join("src/core"), &mut files);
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
        let source = read(&Path::new(ROOT).join(file));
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

#[test]
fn every_command_of_the_hub_refuses_the_session_of_an_actor() {
    let mut refuse = BTreeSet::new();
    let mut files = vec![Path::new(ROOT).join("src/core.rs")];
    sources(&Path::new(ROOT).join("src/core"), &mut files);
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
    for part in std::fs::read_dir(Path::new(ROOT).join("components")).unwrap() {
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
