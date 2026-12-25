//! Wakeups and scheduled drafts that fall due while their session is in the
//! Trash. They are not sent then, and no later restore or restart sends them:
//! each is kept as an ordinary draft, which only a person can send or schedule
//! again. The timeline says why. One that is still ahead keeps its time.

use super::drafts::is_recovery_draft;
use super::*;
use crate::core::hub_managed_calls::PendingSave;

const MISSED_TITLE: &str = "Scheduled message not sent";
const MISSED_DETAIL: &str = "It fell due while this session was in the Trash. It is kept as a draft: send it or schedule it again.";

const UNASKED_TITLE: &str = "Automatic message not sent";
const UNASKED_DETAIL: &str = "It waited in the queue when this session went to the Trash, and no person sent it. It is kept as a draft: send it if it is still wanted.";

/// What a session's timers need once the session lock is released.
#[derive(Default)]
#[must_use]
pub(in crate::core) struct Timers {
    missed: bool,
    /// Prompts that nobody asks for any more were in the queue.
    unasked: bool,
    drafts: Vec<(String, i64)>,
    wakeup: Option<(u64, i64, String)>,
}

impl Hub {
    /// What a session does before its restore is stored, under the session lock.
    pub(in crate::core) fn settle_restored(&self, s: &mut Session) -> Timers {
        let unasked = self.keep_automatic(s);
        let mut timers = self.keep_missed_timers(s);
        timers.unasked = unasked;
        timers
    }

    /// Take everything that no person sent out of the queue. The ledger of a notice
    /// hears that it is not delivered. Whether there was any.
    fn keep_automatic(&self, s: &mut Session) -> bool {
        let moved = crate::restored_queue::keep_automatic(&mut s.queue, &mut s.drafts);
        if moved.is_empty() {
            return false;
        }
        if s.editing
            .as_ref()
            .is_some_and(|id| moved.iter().any(|row| row.id == *id))
        {
            s.editing = None;
            s.editing_token = None;
        }
        // One that is on its way into the turn leaves the drafts when it arrives.
        for held in s.steer_reservations.values_mut() {
            if moved.iter().any(|row| row.id == held.row_id) {
                held.kind = crate::core::SteerSourceKind::Draft;
            }
        }
        let save = PendingSave {
            settled_notices: submit::extract_notice_settlements(&moved),
            ..PendingSave::default()
        };
        let id = s.meta.id.clone();
        self.save_pending_locked(&id, s, save);
        true
    }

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
        if timers.unasked {
            self.persist_steer_reservations(session_id);
        }
        if timers.missed || timers.unasked {
            self.publish_pending_snapshot(session_id, &[]);
            self.tell_kept(session_id, timers.missed, timers.unasked);
        }
    }

    /// Say in the timeline why something is a draft now.
    pub(in crate::core) fn tell_kept(&self, session_id: &str, missed: bool, unasked: bool) {
        let lines = [
            (missed, MISSED_TITLE, MISSED_DETAIL),
            (unasked, UNASKED_TITLE, UNASKED_DETAIL),
        ];
        for (_, title, detail) in lines.into_iter().filter(|(told, ..)| *told) {
            self.push(
                session_id,
                Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": "notice",
                        "severity": "warning",
                        "title": title,
                        "description": detail,
                    }),
                },
            );
        }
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
