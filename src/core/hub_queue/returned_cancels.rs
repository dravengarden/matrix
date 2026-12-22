//! A client's cancel that finds its prompt on the way to the worker. The
//! prompt cannot be taken back there, but it may come back unsent. The cancel
//! is stored until the prompt's fate is known, so that a returned prompt is
//! dropped and not queued again, also after a restart. A prompt that may have
//! reached the agent is never reported as cancelled.

use super::*;

/// Tells the client that its prompt was withdrawn and will not run.
pub const PROMPT_CANCELLED: &str = "cowboy_prompt_cancelled";
/// Tells the client that its cancel came too late to be certain.
pub const PROMPT_CANCEL_UNCERTAIN: &str = "matrix_prompt_cancel_uncertain";

/// Settings a client could fill are bounded; a session has one or two at a time.
const LIMIT: usize = 64;

fn key(session_id: &str) -> String {
    format!(
        "{}{session_id}",
        settings_keys::SESSION_CANCELLED_PROMPTS_PREFIX
    )
}

/// What became of a cancel that removed no queued row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::core) enum LateCancel {
    /// Nothing here has that message id, or it was delivered.
    Unknown,
    /// Remembered until the prompt is delivered or comes back.
    Remembered,
    /// The prompt may have reached the agent and will not come back.
    Uncertain,
}

impl Hub {
    fn cancelled_prompts(&self, session_id: &str) -> Vec<String> {
        self.setting(&key(session_id))
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    /// Whether a restore has cancels to settle.
    pub(in crate::core) fn holds_cancels(&self, session_id: &str) -> bool {
        !self.cancelled_prompts(session_id).is_empty()
    }

    fn save_cancelled_prompts(&self, session_id: &str, cmids: &[String]) {
        let value = if cmids.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::json!(cmids)
        };
        self.set_setting(key(session_id), value);
    }

    /// Whether the client took back this prompt while it was on its way.
    pub(in crate::core) fn is_cancelled(&self, session_id: &str, cmid: Option<&str>) -> bool {
        cmid.is_some_and(|cmid| {
            self.cancelled_prompts(session_id)
                .iter()
                .any(|cancelled| cancelled == cmid)
        })
    }

    /// Settle a cancel that found no queued row, under the session lock: the
    /// prompt cannot return between the look and the note.
    pub(in crate::core) fn cancel_late(
        &self,
        session_id: &str,
        s: &Session,
        cmid: &str,
    ) -> LateCancel {
        // Notices, widgets and supervision settle in ledgers of their own.
        if !Self::is_client_cmid(cmid)
            || cmid.starts_with("widget-")
            || crate::agent_model::is_runtime_ledger_notice_cmid(cmid)
        {
            return LateCancel::Unknown;
        }
        if Self::recovery_park_committed(s, cmid)
            || s.pending_retired_dispatches.iter().any(|id| id == cmid)
        {
            return LateCancel::Uncertain;
        }
        let sent = s.dispatched_cmids.iter().find(|seen| seen.cmid == cmid);
        let echoed = sent.is_some_and(|seen| seen.echoed)
            || s.log.iter().any(|row| row.cmid.as_deref() == Some(cmid));
        if echoed || !(sent.is_some() || self.handed_over(session_id, cmid)) {
            return LateCancel::Unknown;
        }
        self.note_cancel(session_id, cmid);
        LateCancel::Remembered
    }

    fn note_cancel(&self, session_id: &str, cmid: &str) {
        let mut cmids = self.cancelled_prompts(session_id);
        if cmids.iter().any(|known| known == cmid) {
            return;
        }
        cmids.push(cmid.to_owned());
        let surplus = cmids.len().saturating_sub(LIMIT);
        cmids.drain(..surplus);
        self.save_cancelled_prompts(session_id, &cmids);
    }

    /// The prompt's fate is known. Whether a cancel waited for it.
    pub(in crate::core) fn forget_cancel(&self, session_id: &str, cmid: &str) -> bool {
        let mut cmids = self.cancelled_prompts(session_id);
        let before = cmids.len();
        cmids.retain(|known| known != cmid);
        let known = before != cmids.len();
        if known {
            self.save_cancelled_prompts(session_id, &cmids);
        }
        known
    }

    /// The cancelled prompt came back unsent and is gone. Call it after the
    /// queue without the prompt is saved, without the session lock.
    pub(in crate::core) fn finish_cancel(&self, session_id: &str, cmid: Option<&str>) {
        let Some(cmid) = cmid else { return };
        self.forget_cancel(session_id, cmid);
        self.report_cancelled(session_id, cmid);
    }

    pub fn report_cancelled(&self, session_id: &str, cmid: &str) {
        self.answer_cancel(session_id, cmid, PROMPT_CANCELLED);
    }

    pub fn report_uncertain_cancel(&self, session_id: &str, cmid: &str) {
        self.answer_cancel(session_id, cmid, PROMPT_CANCEL_UNCERTAIN);
    }

    fn answer_cancel(&self, session_id: &str, cmid: &str, answer: &str) {
        let update = serde_json::json!({"sessionUpdate": answer, "cmid": cmid});
        self.push(session_id, Event::Update { update });
    }

    /// A worker returned a prompt no command is on record for. Whether it was
    /// cancelled, and so is settled here instead of queued.
    pub fn settle_cancelled_return(&self, session_id: &str, cmid: &str) -> bool {
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return false;
            };
            if !self.is_cancelled(session_id, Some(cmid)) {
                return false;
            }
            Self::release_matching_in_flight_guard(s, Some(cmid), None);
        }
        self.emit_pending(session_id);
        self.finish_cancel(session_id, Some(cmid));
        self.try_drain(session_id);
        true
    }

    /// Settle what a restart interrupted, once the sessions are restored. A
    /// cancelled prompt that never left, or that was returned, is dropped. One
    /// that was handed over is uncertain; its cancel stays noted while its
    /// worker may still return it.
    pub(in crate::core) fn settle_restored_cancels(&self, session_id: &str) {
        let cancelled = self.cancelled_prompts(session_id);
        if cancelled.is_empty() {
            return;
        }
        let (dropped, parked): (Vec<QueuedMessage>, Vec<String>) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let holds = |row: &QueuedMessage| {
                row.cmid
                    .as_ref()
                    .is_some_and(|cmid| cancelled.contains(cmid))
            };
            let dropped = s.queue.extract_if(.., |row| holds(row)).collect();
            let parked = s.drafts.iter().filter(|row| holds(row));
            (dropped, parked.filter_map(|row| row.cmid.clone()).collect())
        };
        self.emit_pending(session_id);
        for row in &dropped {
            self.finish_cancel(session_id, row.cmid.as_deref());
        }
        for cmid in &cancelled {
            let (parked, handed_over) = (parked.contains(cmid), self.handed_over(session_id, cmid));
            if parked || handed_over {
                self.report_uncertain_cancel(session_id, cmid);
            }
            if parked || !handed_over {
                self.forget_cancel(session_id, cmid);
            }
        }
    }
}

#[cfg(test)]
#[path = "returned_cancels_tests.rs"]
mod tests;
