//! Create, delegate, cancel, trash, wake and hibernate: the old names sessions.*.
use super::{super::answer::no, Part};

pub(super) const PART: Part = Part {
    names: &[],
    answer: |_, _| Box::pin(async { no("unsupported_action") }),
};
