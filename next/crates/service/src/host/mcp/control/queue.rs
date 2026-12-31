//! Messages to another session: the old names queue.*.
use super::{super::answer::no, Part};

pub(super) const PART: Part = Part {
    names: &[],
    answer: |_, _| Box::pin(async { no("unsupported_action") }),
};
