//! Reads of the owner's other sessions, the old names sessions.*.
use super::{Family, answer::no};

pub(super) const FAMILY: Family = Family {
    operations: &[],
    receipts: None,
    open: |_| true,
    answer: |_, _| Box::pin(async { no("unsupported_action") }),
};
