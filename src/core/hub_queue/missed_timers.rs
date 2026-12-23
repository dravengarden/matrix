//! Wakeups and scheduled drafts that fall due while their session is in the
//! Trash. They are not sent then, and no later restore or restart sends them:
//! each is kept as an ordinary draft, which only a person can send or schedule
//! again. The timeline says why. One that is still ahead keeps its time.

use super::drafts::is_recovery_draft;
use super::*;
use crate::core::hub_managed_calls::PendingSave;

const MISSED_TITLE: &str = "Scheduled message not sent";
const MISSED_DETAIL: &str = "It fell due while this session was in the Trash. It is kept as a draft: send it or schedule it again.";

/// What a session's timers need once the session lock is released.
#[derive(Default)]
#[must_use]
pub(in crate::core) struct Timers {
    missed: bool,
    drafts: Vec<(String, i64)>,
    wakeup: Option<(u64, i64, String)>,
}

impl Hub {
    /// Take the schedule off everything that is due, in one save with the
    /// wakeup's record. Call it under the session lock, before the session's
    /// restore is stored: a crash between the two writes then sends nothing.
    pub(in crate::core) fn keep_missed_timers(&self, s: &mut Session) -> Timers {
        let mut timers = Timers::default();
        if s.cold_tail.is_some() {
            // Startup never leaves a session with a timer cold.
            return timers;
        }
        let now = rule_now();
        for draft in s
            .drafts
            .iter_mut()
            .filter(|draft| !is_recovery_draft(draft))
        {
            let Some(at) = draft.schedule.as_ref().map(|sc| sc.fire_at_ms) else {
                continue;
            };
            if schedule::missed(at, now) {
                draft.schedule = None;
                s.deferred_scheduled_drafts.retain(|id| *id != draft.id);
                timers.missed = true;
            } else {
                timers.drafts.push((draft.id.clone(), at));
            }
        }
        let mut consumed_wakeup = None;
        // One that a handoff took over is the other session's to settle.
        if s.pending_wakeup_generation.is_none()
            && s.handoff_fences.superseded_by.is_none()
            && let Some((generation, at, prompt)) = s.committed_wakeup.clone()
        {
            if schedule::missed(at, now) {
                s.committed_wakeup = None;
                consumed_wakeup = Some(at);
                s.drafts.push(QueuedMessage {
                    id: self.next_qid(),
                    text: prompt,
                    content: vec![],
                    cmid: None,
                    schedule: None,
                    origin: Some(crate::prompt_origin::DeliveryOrigin::cowboy("schedule")),
                    initiator: None,
                    explicit: None,
                });
                timers.missed = true;
            } else {
                timers.wakeup = Some((generation, at, prompt));
            }
        }
        if timers.missed {
            let save = PendingSave {
                consumed_wakeup,
                ..PendingSave::default()
            };
            let id = s.meta.id.clone();
            self.save_pending_locked(&id, s, save);
        }
        timers
    }

    /// Arm what is still ahead and tell the owner what was missed.
    pub(in crate::core) fn settle_timers(&self, session_id: &str, timers: Timers) {
        for (draft, at) in timers.drafts {
            self.arm_draft_timer(session_id, &draft, at);
        }
        if let Some((generation, at, prompt)) = timers.wakeup {
            self.arm_wakeup_timer(session_id, generation, at, prompt);
        }
        if !timers.missed {
            return;
        }
        self.publish_pending_snapshot(session_id, &[]);
        self.push(
            session_id,
            Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "notice",
                    "severity": "warning",
                    "title": MISSED_TITLE,
                    "description": MISSED_DETAIL,
                }),
            },
        );
        self.broadcast_session(session_id);
    }

    /// A timer went off. Whether its session is in the Trash, where it is
    /// kept instead of sent.
    pub(in crate::core) fn missed_in_trash(&self, session_id: &str) -> bool {
        let timers = {
            let mut sessions = self.inner.sessions.lock();
            let trashed = sessions
                .get_mut(session_id)
                .filter(|s| s.meta.trashed_at_ms.is_some() && !s.meta.closing);
            let Some(s) = trashed else {
                return false;
            };
            self.keep_missed_timers(s)
        };
        self.settle_timers(session_id, timers);
        true
    }
}
