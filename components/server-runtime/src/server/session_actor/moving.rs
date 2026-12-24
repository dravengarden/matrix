//! Moving a session between the Hub and its actor (Slice 4 of Stage 7 in
//! `chg-n24pzc-hub-sunset`). Only the list is here yet.

/// Commands that the actor of a session cannot do yet. A moved session first
/// goes back to the Hub for one, and the command runs there. The names are those
/// of the table "Commands per Provider" of the design. Whoever makes a command
/// work on the actor removes it here in the same commit.
pub const RUNS_IN_THE_HUB: &[&str] = &[
    "schedule_draft",
    "unschedule_draft",
    "drafts.schedule",
    "drafts.unschedule",
    "move_draft",
    "drafts.move",
    "reset_session",
    "sessions.reset",
    "rename_session",
    "sessions.rename",
    "set_config_option",
    "sessions.configure",
    "sessions.config_revert_restore",
    "sessions.update_policy",
    "sessions.context_rollover_set",
    "tools.session_set",
    "sessions.reload",
    "sessions.fork",
    "sessions.duplicate",
    "sessions.context_set",
    "sessions.context_send",
    "sync",
];
