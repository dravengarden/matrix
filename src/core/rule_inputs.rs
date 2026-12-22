//! What the Hub hands to the pure session rules: its clock and its types in
//! the rules' own terms.

use super::Status;
use crate::matrix_session_rules as rules;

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
