//! Keep both sessions resident and the original draft visible while the Store
//! saves the pair. Unrelated edits wait for the outcome before their next save.
use super::*;
use crate::core::session_continuation::{draft_is_reserved, prepare_moved_draft};

struct Side {
    reservation: DraftTransferReservation,
    queue: Vec<QueuedMessage>,
    drafts: Vec<QueuedMessage>,
}

pub(in crate::core::hub_queue) struct DraftMove {
    hub: Hub,
    from: Side,
    to: Side,
}

const BUSY: &str =
    "The draft was not moved. Wait for both sessions to finish saving and try again.";

impl Hub {
    pub(in crate::core::hub_queue) fn plan_draft_move(
        &self,
        from: &str,
        id: &str,
        to: &str,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> Result<Option<DraftMove>, &'static str> {
        let mut sessions = self.inner.sessions.lock();
        for sid in [from, to] {
            if !self.owns_pending_rows(&sessions, sid) {
                return Err(ACTOR_REFUSAL);
            }
            let s = &sessions[sid];
            if s.cold_tail.is_some()
                || self.reject_reserved_trash_mutation(s, None)
                || self.has_unsaved_rows(sid)
            {
                return Err(BUSY);
            }
        }
        let src = &sessions[from];
        if !caller.is_person() && src.pause_needs_person {
            // End a waiting request too. It must not move the draft later
            // when a person resumes the session.
            drop(sessions);
            self.broadcast_error(Some(from.to_owned()), PAUSE_NEEDS_A_PERSON.to_owned());
            return Ok(None);
        }
        // A waiting move can be replayed after the pair has committed.
        let Some(pos) = src.drafts.iter().position(|d| d.id == id) else {
            return Ok(None);
        };
        let mut claims = self.inner.notice_claims.lock();
        if [from, to].iter().any(|&sid| {
            claims.in_flight_pending_commits.contains_key(sid)
                || draft_is_reserved(&sessions[sid], &claims, sid, id)
        }) || sessions[to].drafts.iter().any(|row| row.id == id)
        {
            return Err(BUSY);
        }
        let mut reserve = |sid: &str| {
            let s = sessions.get_mut(sid).expect("both owners checked");
            s.activating_recovery_drafts.insert(id.to_owned());
            claims
                .in_flight_pending_commits
                .insert(sid.to_owned(), Default::default());
            Side {
                reservation: DraftTransferReservation {
                    hub: Arc::downgrade(&self.inner),
                    session_id: sid.to_owned(),
                    draft_id: id.to_owned(),
                },
                queue: Self::durable_queue_snapshot(s),
                drafts: s.drafts.clone(),
            }
        };
        let mut from = reserve(from);
        let mut to = reserve(to);
        let mover = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        to.drafts
            .push(prepare_moved_draft(from.drafts.remove(pos), &mover));
        Ok(Some(DraftMove {
            hub: self.clone(),
            from,
            to,
        }))
    }
}

impl DraftMove {
    async fn persist(&self) -> anyhow::Result<()> {
        let from = &self.from.reservation.session_id;
        let to = &self.to.reservation.session_id;
        let store = self
            .hub
            .residency_store()
            .ok_or_else(|| anyhow::anyhow!("no Store"))?;
        let rx = self
            .hub
            .store_barrier_for(&[from, to])
            .ok_or_else(|| anyhow::anyhow!("writer busy"))?;
        anyhow::ensure!(
            matches!(
                tokio::time::timeout(std::time::Duration::from_secs(20), rx).await,
                Ok(Ok(Ok(true)))
            ),
            "pending saves unconfirmed"
        );
        store
            .transfer_session_pending_atomic(
                from,
                &self.from.queue,
                &self.from.drafts,
                to,
                &self.to.queue,
                &self.to.drafts,
            )
            .await
    }

    pub(in crate::core::hub_queue) async fn save(self) -> Result<(), String> {
        if let Err(error) = self.persist().await {
            tracing::warn!(%error, "draft move refused");
            return self.finish(false);
        }
        #[cfg(test)]
        crate::store::preferences::faults::hit("after draft pair commit").unwrap();
        self.finish(true)
    }

    pub(in crate::core::hub_queue) fn finish(self, committed: bool) -> Result<(), String> {
        let Self { hub, from, to } = self;
        let src = from.reservation.session_id.clone();
        let dst = to.reservation.session_id.clone();
        let id = from.reservation.draft_id.clone();
        let mut sessions = hub.inner.sessions.lock();
        let owned =
            hub.owns_pending_rows(&sessions, &src) && hub.owns_pending_rows(&sessions, &dst);
        let mut claims = hub.inner.notice_claims.lock();
        let mut scheduled = None;
        if committed && owned {
            let s = sessions.get_mut(&src).expect("source checked");
            s.drafts.retain(|row| row.id != id);
            s.deferred_scheduled_drafts.retain(|d| d != &id);
            if s.editing.as_ref() == Some(&id) {
                s.editing = None;
                s.editing_token = None;
            }
            let row = to.drafts.last().expect("prepared draft");
            scheduled = row.schedule.as_ref().map(|sc| sc.fire_at_ms);
            sessions
                .get_mut(&dst)
                .expect("destination checked")
                .drafts
                .push(row.clone());
            hub.record_moved_drafts([(&src, from.drafts), (&dst, to.drafts)]);
        }
        for sid in [&src, &dst] {
            if owned {
                hub.finish_in_flight_pending_commit(sid, &sessions[sid], &mut claims);
            } else {
                claims.in_flight_pending_commits.remove(sid);
            }
        }
        drop(claims);
        drop(sessions);
        // Retarget before releasing the row to editors and to another move.
        if let Some(at) = scheduled {
            hub.cancel_draft_timer(&src, &id);
            hub.arm_draft_timer(&dst, &id, at);
        }
        drop((from.reservation, to.reservation));
        if !owned {
            return Err(ACTOR_REFUSAL.to_owned());
        }
        if !committed {
            return Err(
                "The draft was not moved. Check the original session and try again.".into(),
            );
        }
        if scheduled.is_some() {
            hub.broadcast_session(&src);
            hub.broadcast_session(&dst);
        }
        hub.publish_pending_snapshot(&src, &[]);
        hub.publish_pending_snapshot(&dst, &[]);
        Ok(())
    }
}
