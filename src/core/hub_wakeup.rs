//! Post-ACK, generation-scoped `ScheduleWakeup` arming (`chg-0hf36e` §2).
//!
//! With a Store the live scheduler timer arms only after durable admission
//! (`Store::upsert_wakeup`) acknowledged `Ok(true)` for the session's current
//! `wakeup_generation`. A wakeup Trash refused never arms, so it cannot fire
//! after a later Restore, and an older admission's late ACK never replaces a
//! newer generation. Without a Store (in-memory mode) the timer arms at once.

use super::{Hub, StoreWrite};

impl Hub {
    /// Arm (replace) a session's pending `ScheduleWakeup` — `acp.rs` calls this
    /// when it intercepts the tool. `delay_seconds` is the agent-requested delay
    /// (clamped by the scheduler); the wakeup fires `prompt` as its own turn.
    /// Also persisted in the durable baseline so it survives a restart.
    pub fn schedule_wakeup(&self, session_id: &str, delay_seconds: i64, prompt: String) {
        let fire_at_ms = crate::scheduler::fire_at_from_delay(delay_seconds);
        let Some(tx) = self.inner.store_tx.as_ref() else {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(session_id) else {
                return;
            };
            session.wakeup_generation += 1;
            let generation = session.wakeup_generation;
            session.pending_wakeup_generation = None;
            session.committed_wakeup = Some((generation, fire_at_ms, prompt.clone()));
            self.arm_wakeup_timer(session_id, generation, fire_at_ms, prompt);
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let acks = self.inner.store_acks.clone();
        let (ack_id, admitted) = acks.allocate();
        let generation = {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(session_id) else {
                acks.cancel(ack_id);
                return;
            };
            let generation = session.wakeup_generation + 1;
            // Enqueue under the session lock so Store FIFO order matches
            // generation order; a rejected enqueue leaves the prior admitted
            // wakeup intact.
            if !tx.send(StoreWrite::UpsertWakeup {
                session_id: session_id.to_owned(),
                fire_at_ms,
                prompt: prompt.clone(),
                generation,
                ack_id: Some(ack_id),
            }) {
                acks.cancel(ack_id);
                return;
            }
            session.wakeup_generation = generation;
            session.pending_wakeup_generation = Some(generation);
            generation
        };
        let hub = self.clone();
        let session_id = session_id.to_owned();
        runtime.spawn(async move {
            if matches!(admitted.await, Ok(Ok(true))) {
                hub.arm_wakeup_if_current(&session_id, generation, fire_at_ms, prompt);
            } else {
                hub.release_failed_pending_wakeup(&session_id, generation);
            }
        });
    }

    /// The session's current wakeup generation (`0` before any wakeup).
    #[must_use]
    pub fn wakeup_generation(&self, session_id: &str) -> Option<u64> {
        let sessions = self.inner.sessions.lock();
        sessions.get(session_id).map(|s| s.wakeup_generation)
    }

    /// Arm the live timer for a durably admitted wakeup, only while
    /// `generation` is still the session's current one and the session is
    /// neither in Trash, closing nor deleted. Returns whether it armed.
    pub fn arm_wakeup_if_current(
        &self,
        session_id: &str,
        generation: u64,
        fire_at_ms: i64,
        prompt: String,
    ) -> bool {
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return false;
        };
        let live = session.meta.trashed_at_ms.is_none() && !session.meta.closing;
        if live
            && session
                .committed_wakeup
                .as_ref()
                .is_none_or(|(committed_gen, _, _)| generation > *committed_gen)
        {
            // Record the highest durably admitted generation even if a newer
            // replacement is already pending, so a failed later replacement
            // restores this durable wakeup rather than an older one.
            session.committed_wakeup = Some((generation, fire_at_ms, prompt.clone()));
        }
        let current = live && session.wakeup_generation == generation;
        if current {
            session.pending_wakeup_generation = None;
            self.arm_wakeup_timer(session_id, generation, fire_at_ms, prompt);
        }
        current
    }

    /// Release a failed/rejected replacement wakeup and restore the previously
    /// committed wakeup timer if the session is still live.
    fn release_failed_pending_wakeup(&self, session_id: &str, generation: u64) {
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return;
        };
        if session.pending_wakeup_generation != Some(generation) {
            return;
        }
        session.pending_wakeup_generation = None;
        if session.meta.trashed_at_ms.is_none()
            && !session.meta.closing
            && let Some((committed_gen, fire_at_ms, prompt)) = session.committed_wakeup.clone()
        {
            self.arm_wakeup_timer(session_id, committed_gen, fire_at_ms, prompt);
        }
    }

    /// Clear a session's persisted wakeup only if `generation` is still its
    /// committed generation with no newer replacement pending (and the session
    /// is neither trashed nor closing). Returns whether the fired wakeup should
    /// submit.
    #[must_use]
    pub fn clear_persisted_wakeup_if_current(&self, session_id: &str, generation: u64) -> bool {
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return false;
        };
        let current = session
            .committed_wakeup
            .as_ref()
            .is_some_and(|(committed_gen, _, _)| *committed_gen == generation)
            && session.pending_wakeup_generation.is_none()
            && session.meta.trashed_at_ms.is_none()
            && !session.meta.closing
            // The settlement hands it to the session that took over.
            && session.handoff_fences.superseded_by.is_none();
        if current {
            session.committed_wakeup = None;
            if let Some(tx) = self.inner.store_tx.as_ref() {
                let _ = tx.send(StoreWrite::DeleteWakeup {
                    session_id: session_id.to_owned(),
                });
            }
        }
        current
    }

    /// Drop a wakeup another session received. Returns whether none is left.
    pub(in crate::core) fn discard_wakeup(&self, session_id: &str, generation: u64) -> bool {
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return true;
        };
        if session.pending_wakeup_generation.is_some()
            || session
                .committed_wakeup
                .as_ref()
                .is_none_or(|(committed, _, _)| *committed != generation)
        {
            return false;
        }
        session.committed_wakeup = None;
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::DeleteWakeup {
                session_id: session_id.to_owned(),
            });
        }
        true
    }

    fn arm_wakeup_timer(&self, session_id: &str, generation: u64, fire_at_ms: i64, prompt: String) {
        if let Some(tx) = self.inner.scheduler_tx.lock().as_ref() {
            let _ = tx.try_send(crate::scheduler::ScheduleCmd::Arm {
                session_id: session_id.to_owned(),
                generation,
                fire_at_ms,
                prompt,
            });
        }
    }
}
