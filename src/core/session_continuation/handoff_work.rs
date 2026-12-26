//! Work a handed-off session still owns and the session that took it over.
//! Presentation and dispatch read the same derived successor, so completion
//! notices, wakeups and sub-sessions never disagree about where work belongs.
use crate::core::{Hub, QueuedMessage};

impl Hub {
    /// The Store has forgotten that this session continues another one, and has its
    /// receipt.
    pub fn take_back_continuation(
        &self,
        session_id: &str,
        key: String,
        receipt: serde_json::Value,
    ) {
        self.remove_auth_parent(session_id);
        let mark = format!(
            "{}{session_id}",
            crate::core::settings_keys::SESSION_CONTINUED_FROM_PREFIX
        );
        let mut sessions = self.inner.sessions.lock();
        let before = crate::core::session_parent::sidebar_roots(&sessions);
        {
            let mut settings = self.inner.settings.lock();
            settings.insert(key, receipt);
            settings.remove(&mark);
        }
        let purged = &self.inner.purged_sidebar_continuations;
        let purged = purged.lock().remove(session_id).is_some();
        let known = sessions.get_mut(session_id);
        let continued = known.and_then(|session| session.meta.continued_from.take());
        if purged || continued.is_some() {
            self.reproject_sidebar_parents(&mut sessions, before, Some(session_id));
        }
    }

    /// Re-derive which sessions have been taken over, and their children's
    /// sidebar parents, after an input that is not a visibility or Replace
    /// edge change (an accepted receipt, or the owner's "Continue here").
    pub fn refresh_handoffs(&self, primary: Option<&str>) {
        {
            let mut sessions = self.inner.sessions.lock();
            let before = crate::core::session_parent::sidebar_roots(&sessions);
            self.reproject_sidebar_parents(&mut sessions, before, primary);
        }
        if let Some(id) = primary {
            self.resume_handoff_held_work(id);
        }
    }

    /// The live session that owns the outstanding work of `session_id` now.
    /// `None` means `session_id` still owns it.
    #[must_use]
    pub fn handoff_successor(&self, session_id: &str) -> Option<String> {
        self.inner
            .sessions
            .lock()
            .get(session_id)?
            .handoff_fences
            .superseded_by
            .clone()
    }

    /// Every live session whose outstanding work belongs to another one.
    #[must_use]
    pub fn handed_off_sessions(&self) -> Vec<String> {
        self.inner
            .sessions
            .lock()
            .values()
            .filter(|session| session.handoff_fences.superseded_by.is_some())
            .map(|session| session.meta.id.clone())
            .collect()
    }

    /// A session that owns its work again runs what its fence held.
    pub fn resume_handoff_held_work(&self, session_id: &str) {
        let wakeup = {
            let sessions = self.inner.sessions.lock();
            let Some(session) = sessions
                .get(session_id)
                .filter(|session| session.handoff_fences.superseded_by.is_none())
            else {
                return;
            };
            session
                .committed_wakeup
                .clone()
                .filter(|_| session.pending_wakeup_generation.is_none())
        };
        if let Some((generation, fire_at_ms, prompt)) = wakeup {
            self.arm_wakeup_if_current(session_id, generation, fire_at_ms, prompt);
        }
        self.try_drain(session_id);
    }

    /// Queued Controller completion notices no turn has taken, in order. A row
    /// already being dispatched or withdrawn stays with its current owner.
    #[must_use]
    pub fn undelivered_notice_rows(&self, session_id: &str) -> Vec<QueuedMessage> {
        let sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get(session_id) else {
            return Vec::new();
        };
        let claims = self.inner.notice_claims.lock();
        session
            .queue
            .iter()
            .filter(|row| {
                super::transfer_helpers::waits_as_notice(session, &claims, session_id, row)
            })
            .cloned()
            .collect()
    }

    /// Hand the source's scheduled wakeup to the session that took over. An
    /// own wakeup there wins: a session has one. The source keeps its record
    /// until the destination's is durable, so call this again to finish.
    /// Returns whether the source has no wakeup left.
    pub fn move_wakeup(&self, source: &str, destination: &str) -> bool {
        let (held, pending, received) = {
            let sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get(source) else {
                return true;
            };
            let Some(next) = sessions.get(destination) else {
                return false;
            };
            if next.pending_wakeup_generation.is_some() {
                return false;
            }
            (
                session.committed_wakeup.clone(),
                session.pending_wakeup_generation.is_some(),
                next.committed_wakeup.is_some(),
            )
        };
        let received = received || self.has_wakeup(destination);
        let Some((generation, fire_at_ms, prompt)) = held else {
            return !pending;
        };
        if self.wakes_itself(destination) {
            // Its process never heard of this one, and Matrix wakes no such agent.
            let discarded = self.discard_wakeup(source, generation);
            if discarded {
                self.tell_wakeup_not_sent(destination);
            }
            return discarded;
        }
        if received {
            return self.discard_wakeup(source, generation);
        }
        let delay = (fire_at_ms - chrono::Utc::now().timestamp_millis()).max(0) / 1000;
        self.schedule_wakeup(destination, delay, prompt);
        // In-memory mode arms at once; with a Store the next call finishes.
        self.inner.store_tx.is_none() && self.discard_wakeup(source, generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{SessionOrigin, settings_keys};
    use serde_json::json;

    fn hub(ids: &[&str]) -> Hub {
        let hub = Hub::new();
        for id in ids {
            hub.create_local_session(
                (*id).into(),
                "codex".into(),
                "/tmp".into(),
                (*id).into(),
                SessionOrigin::Web,
                false,
            );
        }
        hub
    }

    fn receipt(hub: &Hub, id: &str, state: &str) {
        hub.set_setting(
            crate::session_context::key(id),
            json!({"revision":1,"applied_revision":1,"delivery":{
                "operation":"op","fingerprint":"fp","session_id":id,"state":state}}),
        );
    }

    #[test]
    fn work_follows_only_an_accepted_handoff_until_the_owner_continues_here() {
        let hub = hub(&["a", "b", "c"]);
        receipt(&hub, "b", "preparing");
        hub.set_continued_from("b", Some("a".into()));
        assert_eq!(hub.handoff_successor("a"), None, "not accepted yet");
        receipt(&hub, "b", "accepted");
        hub.refresh_handoffs(Some("a"));
        assert_eq!(hub.handoff_successor("a").as_deref(), Some("b"));
        hub.set_continued_from("c", Some("b".into()));
        assert_eq!(hub.handoff_successor("a").as_deref(), Some("c"));
        assert_eq!(hub.handoff_successor("b").as_deref(), Some("c"));
        let mut sources = hub.handed_off_sessions();
        sources.sort();
        assert_eq!(sources, ["a", "b"]);
        // B keeps running beside C: A's work stays on the line B continues.
        hub.set_handoff_resumed("b", true);
        assert_eq!(hub.handoff_successor("b"), None);
        hub.set_handoff_resumed("a", true);
        assert_eq!(hub.handoff_successor("a"), None);
        hub.set_handoff_resumed("a", false);
        assert!(hub.handoff_successor("a").is_some());
    }

    #[test]
    fn a_cancelled_destination_gives_its_work_back() {
        let hub = hub(&["a", "b"]);
        hub.set_setting(
            crate::session_context::key("b"),
            json!({"revision":1,"applied_revision":1,"delivery":{
                "operation":"op","fingerprint":"fp","session_id":"b","state":"cancelled",
                "returned":{"source_session_id":"a","text":"hi"}}}),
        );
        hub.set_setting(
            format!("{}b", settings_keys::SESSION_CONTINUED_FROM_PREFIX),
            serde_json::Value::Null,
        );
        hub.refresh_handoffs(None);
        assert_eq!(hub.handoff_successor("b").as_deref(), Some("a"));
        assert_eq!(hub.handoff_successor("a"), None);
    }

    #[test]
    fn a_replaced_session_keeps_notices_queued_and_hands_over_its_wakeup() {
        let hub = hub(&["a", "b"]);
        receipt(&hub, "b", "accepted");
        hub.set_continued_from("b", Some("a".into()));
        assert!(hub.submit_peer_notice("a", "child:prompt", "done".into()));
        assert_eq!(hub.undelivered_notice_rows("a").len(), 1);
        hub.schedule_wakeup("a", 3600, "look again".into());
        let generation = hub.wakeup_generation("a").unwrap();
        assert!(!hub.clear_persisted_wakeup_if_current("a", generation));
        assert!(hub.move_wakeup("a", "b"));
        assert!(hub.move_wakeup("a", "b"), "nothing is left to move");
        let moved = hub.wakeup_generation("b").unwrap();
        assert!(hub.clear_persisted_wakeup_if_current("b", moved));
    }

    /// Claude wakes itself, but not for a wakeup that it never asked for. It may
    /// still have one of its own that an earlier release stored.
    #[test]
    fn a_wakeup_is_not_handed_to_an_agent_that_wakes_itself() {
        for own in [false, true] {
            is_not_handed_over(own);
        }
    }

    fn is_not_handed_over(own: bool) {
        let hub = hub(&["a"]);
        let (id, cwd, title) = ("b".into(), "/tmp".into(), "b".into());
        hub.create_local_session(
            id,
            "claude-code".into(),
            cwd,
            title,
            SessionOrigin::Web,
            false,
        );
        hub.schedule_wakeup("a", 3600, "look again".into());
        if own {
            hub.schedule_wakeup("b", 3600, "its own".into());
        }
        for _ in 0..2 {
            assert!(hub.move_wakeup("a", "b"));
        }
        assert!(!hub.has_wakeup("a"));
        assert_eq!(hub.has_wakeup("b"), own);
        let (log, _) = hub.snapshot("b").unwrap();
        let told = log.iter().filter(|entry| {
            matches!(&entry.event, crate::core::Event::Update { update }
                if update["title"] == "Scheduled wakeup not sent")
        });
        assert_eq!(told.count(), 1);
    }

    #[test]
    fn the_hub_moves_no_queue_to_or_from_a_session_of_an_actor() {
        use super::super::{CancelHandoffBegin, PendingTransferBegin};
        use crate::core::ActorView;
        let person = crate::prompt_origin::RequestCaller::Person;
        for of_an_actor in ["src", "dst"] {
            let hub = hub(&["src", "dst"]);
            for id in ["src", "dst"] {
                hub.add_draft(id, "x".into(), Vec::new(), None, &person);
            }
            hub.show_actor(of_an_actor, Some(ActorView::default()));
            let moved = hub.begin_transfer_pending_on_replace("src", "dst", None, &person);
            assert!(matches!(moved, PendingTransferBegin::Ineligible));
            let moved = hub.begin_restore_drafts_on_cancel_replay("dst", "src", &person);
            assert!(matches!(moved, PendingTransferBegin::Ineligible));
            let back = hub.begin_cancel_handoff_with_restore("dst", "src", "c", &[], &person);
            assert!(matches!(back, CancelHandoffBegin::Refused));
            hub.show_actor(of_an_actor, None);
        }
    }

    #[test]
    fn a_fork_copies_the_drafts_of_an_actor_only_when_it_knows_them() {
        use crate::core::{ActorRow, ActorRows, ActorView};
        let hub = hub(&["src", "dst"]);
        let caller = crate::prompt_origin::RequestCaller::Person;
        let row = |id: &str, text: bool, in_use: bool| {
            let row = serde_json::json!({"id": id, "text": "", "cmid": id});
            let mut row = ActorRow::new(serde_json::from_value(row).unwrap(), false);
            row.in_use = in_use;
            if text {
                row.give(format!("text of {id}"), Vec::new());
            }
            row
        };
        let show = |id: &str, drafts: Vec<ActorRow>| {
            hub.show_actor(id, Some(ActorView::default()));
            let rows = ActorRows {
                drafts,
                ..ActorRows::default()
            };
            hub.show_actor_rows(id, rows);
        };
        let copy = || hub.copy_drafts_for_fork("src", "dst", &caller);
        let copied = || hub.queue_and_drafts("dst", |_| true).unwrap().1;
        hub.show_actor("src", Some(ActorView::default()));
        assert!(copy().is_err(), "nothing is known");
        show("src", vec![row("a", true, false), row("b", false, false)]);
        assert!(copy().is_err(), "a text is missing");
        assert!(copied().is_empty());
        show("src", vec![row("a", true, false), row("b", true, true)]);
        assert_eq!(copy(), Ok(1), "one is being steered or moved");
        assert_eq!(copied()[0].text, "text of a");
        assert_eq!(copy(), Ok(0));

        // The copy went to an actor before the answer was seen.
        let mut has = row("x", true, false);
        has.row.cmid = Some("fork-draft:src:a".to_owned());
        show("dst", vec![has]);
        assert_eq!(copy(), Ok(0));
        show("dst", vec![row("y", true, false)]);
        assert!(copy().is_err());
    }
}
