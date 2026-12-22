//! What the Hub hands to the pure session rules: its clock and its types in
//! the rules' own terms.

use super::{Envelope, Event, Status};
use crate::matrix_session_rules::{self as rules, transcript::Row};

pub(super) fn rule_now() -> rules::Now {
    rules::Now::from_unix_ms(super::now_ms())
}

pub(super) const fn rule_status(status: Status) -> rules::Status {
    match status {
        Status::Starting => rules::Status::Starting,
        Status::Running => rules::Status::Running,
        Status::Busy => rules::Status::Busy,
        Status::Exited => rules::Status::Exited,
        Status::Crashed => rules::Status::Crashed,
        Status::Interrupted => rules::Status::Interrupted,
    }
}

/// A held event as the transcript rules see it.
pub(super) fn rule_row(envelope: &Envelope) -> Row<'_> {
    let update = match &envelope.event {
        Event::Update { update } => update,
        Event::TurnEnd { .. } => return Row::TurnEnded,
        _ => return Row::Other,
    };
    match update["sessionUpdate"].as_str() {
        Some("user_message_chunk") => Row::Prompt {
            steered: update
                .pointer("/_meta/cowboyDelivery")
                .and_then(serde_json::Value::as_str)
                == Some("current_turn"),
        },
        Some("agent_message_chunk") => Row::Answer {
            id: update["messageId"].as_str(),
        },
        Some("agent_thought_chunk" | "tool_call") => Row::Work,
        Some(crate::context_rollover::MARKER) => Row::Renewed {
            before: update["before"].as_u64(),
        },
        Some(kind) if crate::context_rollover::is_boundary_update(kind) => Row::Cleared,
        _ => Row::Other,
    }
}

pub(super) fn rule_rows(log: &[Envelope]) -> Vec<Row<'_>> {
    log.iter().map(rule_row).collect()
}
