//! What the Hub hands to the pure session rules: its clock and its types in
//! the rules' own terms.

use crate::matrix_session_rules as rules;

pub(super) fn rule_now() -> rules::Now {
    rules::Now::from_unix_ms(super::now_ms())
}
