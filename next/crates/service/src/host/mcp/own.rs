//! Reads of the agent's own session, the old names session.*.
//! The session is the one of the binding, never one that a program names.
use super::{Family, answer::no};

pub(super) const FAMILY: Family = Family {
    operations: &[],
    receipts: None,
    open: |_| true,
    answer: |_, _| Box::pin(async { no("unsupported_action") }),
};
