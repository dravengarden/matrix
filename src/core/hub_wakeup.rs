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
            self.arm_wakeup_timer(session_id, fire_at_ms, prompt);
            return;
        };
        let Some(generation) = self.next_wakeup_generation(session_id) else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let acks = self.inner.store_acks.clone();
        let (ack_id, admitted) = acks.allocate();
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
        let hub = self.clone();
        let session_id = session_id.to_owned();
        runtime.spawn(async move {
            if matches!(admitted.await, Ok(Ok(true))) {
                hub.arm_wakeup_if_current(&session_id, generation, fire_at_ms, prompt);
            }
        });
    }

    /// Advance and return a live session's wakeup generation.
    fn next_wakeup_generation(&self, session_id: &str) -> Option<u64> {
        let mut sessions = self.inner.sessions.lock();
        let session = sessions.get_mut(session_id)?;
        session.wakeup_generation += 1;
        Some(session.wakeup_generation)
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
        let current = {
            let sessions = self.inner.sessions.lock();
            sessions.get(session_id).is_some_and(|s| {
                s.wakeup_generation == generation
                    && s.meta.trashed_at_ms.is_none()
                    && !s.meta.closing
            })
        };
        if current {
            self.arm_wakeup_timer(session_id, fire_at_ms, prompt);
        }
        current
    }

    fn arm_wakeup_timer(&self, session_id: &str, fire_at_ms: i64, prompt: String) {
        if let Some(tx) = self.inner.scheduler_tx.lock().as_ref() {
            let _ = tx.try_send(crate::scheduler::ScheduleCmd::Arm {
                session_id: session_id.to_owned(),
                fire_at_ms,
                prompt,
            });
        }
    }
}
