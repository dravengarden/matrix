//! Create, delegate, cancel, trash, wake and hibernate: the old names sessions.*.
use super::Part;

pub(super) const PART: Part = Part {
    operations: &[],
    answer: |write| Box::pin(async move { write.refused("capability_disabled".into()) }),
};
