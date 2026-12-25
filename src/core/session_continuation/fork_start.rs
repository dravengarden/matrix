//! What a fork or a copy begins with: its title and the drafts of its source.
use super::transfer_helpers::{DRAFTS_NOT_READ, draft_is_reserved, plan_fork_draft_copies};
use crate::core::{Hub, QueuedMessage};

/// The marks in the title of a session that was made from another one.
pub const FORK: &str = "(fork)";
pub const COPY: &str = "(copy)";

/// The title of what is made from the session with this title.
#[must_use]
pub fn marked_title(source: &str, mark: &str) -> String {
    if source.ends_with(&format!(" {mark}")) {
        source.to_owned()
    } else {
        format!("{source} {mark}")
    }
}

impl Hub {
    /// The drafts that a fork of `source` begins with, if its actor gets them right
    /// away. [`Self::copy_drafts_for_fork`] then finds them there.
    ///
    /// # Errors
    /// An actor has them, and they cannot be read.
    pub fn drafts_for_fork(
        &self,
        source: &str,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> Result<Vec<QueuedMessage>, String> {
        let mover = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        self.fork_drafts(&self.inner.sessions.lock(), source, &mover)
    }

    pub(super) fn fork_drafts(
        &self,
        sessions: &std::collections::HashMap<String, crate::core::Session>,
        source: &str,
        mover: &crate::prompt_origin::DeliveryOrigin,
    ) -> Result<Vec<QueuedMessage>, String> {
        let drafts = if self.actor_has_rows(source) {
            (self.actor_drafts_for_fork(source)).ok_or(DRAFTS_NOT_READ)?
        } else {
            let claims = self.inner.notice_claims.lock();
            let Some(src) = sessions.get(source) else {
                return Ok(Vec::new());
            };
            let free = |it: &&QueuedMessage| !draft_is_reserved(src, &claims, source, &it.id);
            src.drafts.iter().filter(free).cloned().collect()
        };
        Ok(plan_fork_draft_copies(drafts, source, mover, || {
            self.next_qid()
        }))
    }
}
