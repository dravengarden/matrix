//! Progress of one prompt another session queued, and the notice that tells
//! the sender its prompt's turn ended. See `docs/agent-api.md`
//! ("Session completion notices").

use super::*;
use crate::store::agent_api_operations::prompt_evidence::FinalAssistantText;

/// Where one queued prompt stands in its target session. A result is bound
/// to the prompt's own turn: the first `TurnEnd` after its echoed user
/// message, never the session's later state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptProgress {
    /// The target is missing.
    Gone,
    /// Still waiting in the target's queue.
    Queued,
    /// Handed to the target's worker; its turn has not ended.
    Running,
    /// The prompt's turn ended with this stop reason. `echo_seq` is the
    /// prompt's echoed user message, the start of that turn.
    Finished { stop_reason: String, echo_seq: u64 },
    /// The prompt ran but its turn never ended: the worker stopped (the
    /// status) or a later prompt started without a turn end.
    Stopped(Status),
    /// A draft of the target: a person moved it there, or the target came back from
    /// the Trash. Only a person sends it.
    Drafted,
    /// Neither queued nor provably run: removed, a dispatch
    /// that never reached the worker, or evidence that left the bounded hot
    /// window. Only an observer that saw it queued can call it withdrawn.
    Unknown,
}

#[derive(Debug, PartialEq, Eq)]
pub struct HotTurnSummary {
    pub stop_reason: String,
    pub final_text: String,
    pub tool_calls: u32,
    pub usage: Option<crate::agent_model::TurnUsage>,
}

impl PromptProgress {
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Gone => "gone",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Finished { .. } => "finished",
            Self::Stopped(_) => "stopped",
            Self::Drafted => "held_as_draft",
            Self::Unknown => "unknown",
        }
    }

    /// Whether the prompt may still change state.
    #[must_use]
    pub fn pending(&self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

/// Whether a user-message echo is a block steered into a running turn.
fn is_steering_echo(entry: &Envelope) -> bool {
    matches!(
        &entry.event,
        Event::Update { update }
            if update
                .pointer("/_meta/cowboyDelivery")
                .and_then(serde_json::Value::as_str)
                == Some("current_turn")
    )
}

/// The trusted Cowboy origin source of a durable Controller notice.
fn notice_source(cmid: &str) -> &'static str {
    if cmid.starts_with(crate::agent_model::APPROVAL_NOTICE_PREFIX) {
        "approval_notice"
    } else {
        "session_notice"
    }
}

/// The receipt for a store write containing the exact peer notice queue row.
pub struct PeerNoticeQueueWrite {
    pub row_id: String,
    pub ack: StoreAckRx,
}

impl Hub {
    #[must_use]
    pub fn is_delegated_executor(&self, session_id: &str) -> bool {
        self.setting(&format!(
            "{}{session_id}",
            settings_keys::DELEGATION_TASK_PREFIX
        ))
        .is_some()
    }

    pub fn broadcast_peer_watches_updated(&self, session_id: &str) {
        self.fanout(Outbound::PeerWatchesUpdated {
            session_id: session_id.to_owned(),
        });
    }

    /// Publish the current watch projection without persisting it as session state.
    pub fn set_peer_awaiting(
        &self,
        session_id: &str,
        awaiting: Option<crate::model::SessionAwaiting>,
    ) {
        let mut sessions = self.inner.sessions.lock();
        if let Some(session) = sessions.get_mut(session_id)
            && session.meta.awaiting != awaiting
        {
            session.meta.awaiting = awaiting;
            self.broadcast_session_locked(&sessions, session_id);
        }
    }

    /// Borrow the session for a bounded, read-only projection.
    pub(in crate::core) fn inspect_session<T>(
        &self,
        id: &str,
        read: impl FnOnce(&Session) -> T,
    ) -> Option<T> {
        self.inner.sessions.lock().get(id).map(read)
    }

    #[must_use]
    pub fn pending_scheduled_drafts(&self, session_id: &str) -> usize {
        self.inspect_session(session_id, |session| self.schedules(session).len())
            .unwrap_or(0)
    }

    /// Submit a prompt no human sent (call notice, peer notice, scheduled wakeup).
    pub fn submit_automatic(
        &self,
        session_id: &str,
        text: String,
        cmid: String,
        source: &str,
    ) -> super::PromptAdmission {
        self.submit_automatic_firing(session_id, text, cmid, source, None)
    }

    /// [`Self::submit_automatic`], using up `wakeup` when the prompt is stored.
    pub(super) fn submit_automatic_firing(
        &self,
        session_id: &str,
        text: String,
        cmid: String,
        source: &str,
        wakeup: Option<super::hub_wakeup::FiredWakeup>,
    ) -> super::PromptAdmission {
        let origin = crate::prompt_origin::DeliveryOrigin::cowboy(source);
        self.submit_inner(
            session_id,
            text,
            Vec::new(),
            Some(cmid),
            false,
            false,
            Some(origin.clone()),
            origin,
            wakeup,
        )
    }

    /// Whether this automatic prompt was newly admitted to the Hub.
    fn admit_automatic(&self, session_id: &str, text: String, cmid: String, source: &str) -> bool {
        matches!(
            self.submit_automatic(session_id, text, cmid, source),
            super::PromptAdmission::Accepted { .. }
        )
    }

    fn keeps_as_draft(&self, s: &super::Session, cmid: &str) -> bool {
        self.actor_drafts(s, cmid)
            || (s.drafts.iter())
                .any(|draft| draft.cmid.as_deref() == Some(cmid) && draft.schedule.is_none())
    }

    /// Observe the prompt `cmid` queued into `session_id`. Reads only the
    /// in-memory queue, dispatch window and hot transcript; never wakes a worker.
    /// A closing session stays observable: a failed close keeps it.
    #[must_use]
    pub fn prompt_progress(&self, session_id: &str, cmid: &str) -> PromptProgress {
        let sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get(session_id) else {
            return PromptProgress::Gone;
        };
        if self.initial_prompt_auto_trashed(s, cmid) {
            return PromptProgress::Stopped(Status::Crashed);
        }
        if self.has_in_queue(s, |queued| queued == cmid) {
            return PromptProgress::Queued;
        }
        let busy =
            self.waiting(s).in_flight || matches!(s.meta.status, Status::Busy | Status::Starting);
        let echo = s
            .log
            .iter()
            .rposition(|entry| entry.cmid.as_deref() == Some(cmid) && is_user_message_chunk(entry));
        let Some(echo) = echo else {
            // Dispatched but not echoed: still starting, or the dispatch
            // never reached the worker (a preflight requeue or failure).
            let leaves = self.actor_sends(s, cmid);
            let dispatched = leaves
                || s.dispatched_cmids.iter().any(|p| p.cmid == cmid)
                || s.dispatched_origins
                    .get(cmid)
                    .is_some_and(|record| !record.undelivered_retired);
            // With a cut hot prefix, provenance alone cannot tell whether
            // this prompt already echoed and finished before a later Busy
            // turn. Only an un-echoed dispatch in this process's current
            // epoch is conclusive; otherwise let the durable reader decide.
            let echo_absent = leaves
                || s.reached_start
                || s.dispatched_cmids
                    .iter()
                    .any(|p| p.cmid == cmid && p.epoch == s.in_flight_epoch && !p.echoed);
            return if dispatched && busy && echo_absent {
                PromptProgress::Running
            } else if self.keeps_as_draft(s, cmid) {
                PromptProgress::Drafted
            } else {
                PromptProgress::Unknown
            };
        };
        let echo_seq = s.log[echo].seq;
        for entry in s.log.iter().skip(echo + 1) {
            match &entry.event {
                Event::TurnEnd { stop_reason, .. } => {
                    return PromptProgress::Finished {
                        stop_reason: stop_reason.clone(),
                        echo_seq,
                    };
                }
                // A block steered into this running turn (`current_turn`
                // delivery) belongs to the same turn, as in the durable notice
                // turn-boundary predicate; only a later prompt starts another.
                _ if is_user_message_chunk(entry)
                    && !is_steering_echo(entry)
                    && entry.cmid.as_deref().is_some_and(|other| other != cmid) =>
                {
                    return PromptProgress::Stopped(Status::Interrupted);
                }
                _ => {}
            }
        }
        if busy {
            PromptProgress::Running
        } else {
            PromptProgress::Stopped(s.meta.status)
        }
    }

    /// Summarize the prompt's own completed turn, but only when its entire
    /// interval is still in the hot log. Never count a trimmed tool prefix
    /// as a zero-work turn.
    #[must_use]
    pub fn hot_turn_summary(&self, session_id: &str, echo_seq: u64) -> Option<HotTurnSummary> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        if !s.reached_start && s.log.first().is_none_or(|entry| entry.seq > echo_seq) {
            return None;
        }
        let echo = s
            .log
            .binary_search_by_key(&echo_seq, |entry| entry.seq)
            .ok()?;
        if !is_user_message_chunk(&s.log[echo]) {
            return None;
        }
        let cmid = s.log[echo].cmid.as_deref();
        let turn = &s.log[echo + 1..];
        let end = turn
            .iter()
            .position(|entry| matches!(entry.event, Event::TurnEnd { .. }))?;
        if turn[..end].iter().any(|entry| {
            is_user_message_chunk(entry)
                && !is_steering_echo(entry)
                && entry.cmid.is_some()
                && entry.cmid.as_deref() != cmid
        }) {
            return None;
        }
        let Event::TurnEnd { stop_reason, usage } = &turn[end].event else {
            return None;
        };
        let updates = turn[..end].iter().filter_map(|entry| match &entry.event {
            Event::Update { update } => Some(update),
            _ => None,
        });
        let mut tool_ids = HashSet::new();
        let mut anonymous = 0_u32;
        for update in updates.clone() {
            let kind = update["sessionUpdate"].as_str();
            if matches!(kind, Some("tool_call" | "tool_call_update")) {
                if let Some(id) = update["toolCallId"].as_str().filter(|id| !id.is_empty()) {
                    tool_ids.insert(id);
                } else if kind == Some("tool_call") {
                    anonymous = anonymous.saturating_add(1);
                }
            }
        }
        let mut answer = FinalAssistantText::new(&s.meta.provider, &s.meta.provider_version);
        for update in updates.rev() {
            if !answer.push(update) {
                break;
            }
        }
        Some(HotTurnSummary {
            stop_reason: stop_reason.clone(),
            final_text: answer.finish(),
            tool_calls: anonymous.saturating_add(u32::try_from(tool_ids.len()).unwrap_or(u32::MAX)),
            usage: *usage,
        })
    }

    /// Admit an exact queue snapshot under the pending-commit ordering fence.
    /// Restored dispatch provenance cannot prove that a worker received a prompt.
    /// The caller holds the per-session pending commit lock through the ack.
    pub fn queue_durable_peer_notice(
        &self,
        sender: &str,
        owner: Option<&str>,
        cmid: &str,
        text: &str,
    ) -> Option<PeerNoticeQueueWrite> {
        if self.refuses_actor(sender, None) {
            return None;
        }
        let mut sessions = self.inner.sessions.lock();
        let session = sessions.get_mut(sender)?;
        if session.meta.closing || session.meta.owner_user_id.as_deref() != owner {
            return None;
        }
        let claims = self.inner.notice_claims.lock();
        if claims.in_flight_pending_commits.contains_key(sender)
            || session
                .log
                .iter()
                .any(|entry| entry.cmid.as_deref() == Some(cmid) && is_user_message_chunk(entry))
        {
            return None;
        }

        let mut queue = Self::durable_queue_snapshot(session);
        let existing = queue.iter().find(|row| row.cmid.as_deref() == Some(cmid));
        let added = if existing.is_none() {
            // An actual dispatch by this process may still be on its way to the
            // worker. Wait for its result without trusting hydrated provenance.
            if session.in_flight
                && session
                    .dispatched_cmids
                    .iter()
                    .any(|entry| entry.epoch == session.in_flight_epoch && entry.cmid == cmid)
            {
                return None;
            }
            let origin = crate::prompt_origin::DeliveryOrigin::cowboy(notice_source(cmid));
            Some(QueuedMessage {
                id: self.next_qid(),
                text: text.to_owned(),
                content: Vec::new(),
                cmid: Some(cmid.to_owned()),
                schedule: None,
                origin: Some(origin.clone()),
                initiator: Some(origin),
                explicit: None,
            })
        } else {
            None
        };
        let row_id = existing.or(added.as_ref())?.id.clone();
        queue.extend(added.iter().cloned());
        let ack = self.send_acked_update_pending(
            sender,
            queue,
            session.drafts.clone(),
            Vec::new(),
            Vec::new(),
            false,
        )?;
        if let Some(row) = added {
            session.queue.push(row);
        }
        drop(claims);
        drop(sessions);
        self.publish_pending_snapshot(sender, &[]);
        Some(PeerNoticeQueueWrite { row_id, ack })
    }

    /// The recipient's current durable `(queue, drafts)` snapshot.
    #[must_use]
    pub fn durable_pending_snapshot(
        &self,
        session_id: &str,
    ) -> Option<(Vec<QueuedMessage>, Vec<QueuedMessage>)> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(session_id)?;
        Some((
            Self::durable_queue_snapshot(session),
            session.drafts.clone(),
        ))
    }

    /// The exact durable `(queue, drafts)` snapshot that would carry the peer
    /// notice, WITHOUT writing or mutating anything: the Store persists it in
    /// the same transaction as the notice ledger row (and the watches it
    /// retires), then [`Self::queue_durable_peer_notice`] admits the live row.
    /// Applies the same admission checks as the live write.
    #[must_use]
    pub fn prepare_durable_peer_notice(
        &self,
        sender: &str,
        owner: Option<&str>,
        cmid: &str,
        text: &str,
    ) -> Option<(Vec<QueuedMessage>, Vec<QueuedMessage>)> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(sender)?;
        if session.meta.closing || session.meta.owner_user_id.as_deref() != owner {
            return None;
        }
        let claims = self.inner.notice_claims.lock();
        if claims.in_flight_pending_commits.contains_key(sender)
            || session
                .log
                .iter()
                .any(|entry| entry.cmid.as_deref() == Some(cmid) && is_user_message_chunk(entry))
        {
            return None;
        }
        drop(claims);
        let mut queue = Self::durable_queue_snapshot(session);
        if let Some(existing) = queue.iter().find(|row| row.cmid.as_deref() == Some(cmid)) {
            let expected = notice_source(cmid);
            let trusted = matches!(
                &existing.origin,
                Some(crate::prompt_origin::DeliveryOrigin::Cowboy { source })
                    if source == expected
            );
            if !trusted {
                return None;
            }
        } else {
            if session.in_flight
                && session
                    .dispatched_cmids
                    .iter()
                    .any(|entry| entry.epoch == session.in_flight_epoch && entry.cmid == cmid)
            {
                return None;
            }
            let origin = crate::prompt_origin::DeliveryOrigin::cowboy(notice_source(cmid));
            queue.push(QueuedMessage {
                id: self.next_qid(),
                text: text.to_owned(),
                content: Vec::new(),
                cmid: Some(cmid.to_owned()),
                schedule: None,
                origin: Some(origin.clone()),
                initiator: Some(origin),
                explicit: None,
            });
        }
        Some((queue, session.drafts.clone()))
    }

    /// Whether `sender`'s durable queue holds a non-Cowboy row with `cmid`
    /// (e.g., a pre-S3 client-authored message using a reserved prefix).
    #[must_use]
    pub fn has_foreign_queued_cmid(&self, sender: &str, cmid: &str) -> bool {
        let expected = notice_source(cmid);
        let sessions = self.inner.sessions.lock();
        sessions.get(sender).is_some_and(|session| {
            Self::durable_queue_snapshot(session).iter().any(|row| {
                row.cmid.as_deref() == Some(cmid)
                    && !matches!(
                        &row.origin,
                        Some(crate::prompt_origin::DeliveryOrigin::Cowboy { source })
                            if source == expected
                    )
            })
        })
    }

    /// Whether `sender`'s durable queue holds a trusted Cowboy row for `cmid`.
    #[must_use]
    pub fn has_trusted_queued_cmid(&self, sender: &str, cmid: &str) -> bool {
        let expected = notice_source(cmid);
        let sessions = self.inner.sessions.lock();
        sessions.get(sender).is_some_and(|session| {
            Self::durable_queue_snapshot(session).iter().any(|row| {
                row.cmid.as_deref() == Some(cmid)
                    && matches!(
                        &row.origin,
                        Some(crate::prompt_origin::DeliveryOrigin::Cowboy { source })
                            if source == expected
                    )
            })
        })
    }

    /// Remove only a trusted Cowboy queued notice row matching `cmid`, leaving
    /// any foreign client-authored row with the same CMID untouched.
    pub fn remove_trusted_queued_by_cmid(&self, sender: &str, cmid: &str) -> bool {
        let expected = notice_source(cmid);
        let row_id = {
            let sessions = self.inner.sessions.lock();
            sessions.get(sender).and_then(|session| {
                session
                    .queue
                    .iter()
                    .find(|row| {
                        row.cmid.as_deref() == Some(cmid)
                            && matches!(
                                &row.origin,
                                Some(crate::prompt_origin::DeliveryOrigin::Cowboy { source })
                                    if source == expected
                            )
                    })
                    .map(|row| row.id.clone())
            })
        };
        row_id.is_some_and(|id| self.remove_queued_by_id_if_cmid(sender, &id, cmid))
    }

    /// Older Controllers dropped a returned notice's memory wait after an
    /// idle hibernation was recorded as a crash. Only recover an internal
    /// notice still at the head, never infer delivery from a dispatch record.
    pub fn stranded_reclaim_notice(&self, id: &str) -> Option<String> {
        self.inspect_session(id, |s| {
            let head = s.queue.first()?;
            let Some(crate::prompt_origin::DeliveryOrigin::Cowboy { source }) = &head.origin else {
                return None;
            };
            if source != "session_notice"
                || latest_crash_detail_for_session(s)?
                    != "agent subprocess exited mid-session (signal: 15 (SIGTERM))"
            {
                return None;
            }
            let prior = s.log.iter().rev().find_map(|entry| match &entry.event {
                Event::Lifecycle { status, .. } if *status != Status::Crashed => Some(*status),
                _ => None,
            });
            let cmid = head.cmid.as_deref()?;
            (prior == Some(Status::Running)
                && cmid.starts_with(crate::agent_model::PEER_NOTICE_PREFIX)
                && !s.log.iter().any(|entry| {
                    entry.cmid.as_deref() == Some(cmid) && is_user_message_chunk(entry)
                }))
            .then(|| cmid.to_owned())
        })?
    }

    /// Wake the exact durable notice if it is at the head and can run.
    pub fn drain_peer_notice(&self, sender: &str, row_id: &str) {
        self.drain_specific_head(sender, row_id, true, None);
    }

    /// Queue the sender's notice that the turn of a prompt it sent ended.
    /// The id makes a repeat a no-op.
    pub fn submit_peer_notice(&self, session_id: &str, key: &str, text: String) -> bool {
        let cmid = format!("{}{key}", crate::agent_model::PEER_NOTICE_PREFIX);
        self.admit_automatic(session_id, text, cmid, "session_notice")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub_with(id: &str, provider: &str) -> Hub {
        let hub = Hub::new();
        hub.create_local_session(
            id.to_owned(),
            provider.to_owned(),
            "/tmp".to_owned(),
            "t".to_owned(),
            SessionOrigin::Web,
            false,
        );
        hub
    }

    fn echo(hub: &Hub, session: &str, cmid: &str) {
        hub.push_tagged(
            session,
            Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "user_message_chunk",
                    "content": {"type": "text", "text": cmid}
                }),
            },
            Some(cmid.to_owned()),
        );
    }

    fn turn_end(hub: &Hub, session: &str, stop: &str) {
        hub.push(
            session,
            Event::TurnEnd {
                stop_reason: stop.to_owned(),
                usage: None,
            },
        );
    }

    #[test]
    fn prompt_progress_observes_restored_unretired_dispatch_without_arming_local_epoch() {
        use crate::prompt_origin::{DeliveryOrigin, PromptDispatchRecord};

        let hub = Hub::new();
        hub.restore_reconciling_runtime(vec![
            crate::core::runtime_reconciliation_tests::restored_busy("peer"),
        ]);
        let origin = DeliveryOrigin::peer("planner");
        hub.hydrate_prompt_dispatches(
            [("active", false, 2), ("retired", true, 1)]
                .into_iter()
                .map(|(cmid, retired, seq)| PromptDispatchRecord {
                    session_id: "peer".into(),
                    cmid: cmid.into(),
                    origin: origin.clone(),
                    trigger: origin.clone(),
                    dispatched_at_ms: 100,
                    undelivered_retired: retired,
                    dispatch_seq: seq,
                })
                .collect(),
        );
        assert_eq!(
            hub.prompt_progress("peer", "active"),
            PromptProgress::Running
        );
        assert_eq!(
            hub.prompt_progress("peer", "retired"),
            PromptProgress::Unknown
        );
        assert!(
            hub.inner.sessions.lock()["peer"]
                .dispatched_cmids
                .is_empty()
        );
    }

    #[test]
    fn prompt_progress_hot_summary_requires_a_complete_turn_and_counts_distinct_tools() {
        use serde_json::json;

        let hub = hub_with("peer", "codex");
        echo(&hub, "peer", "op");
        let seq = hub.last_event_seq("peer").unwrap();
        assert!(hub.hot_turn_summary("peer", seq).is_none());
        for update in [
            json!({"sessionUpdate":"tool_call", "toolCallId":"one"}),
            json!({"sessionUpdate":"tool_call_update", "toolCallId":"one", "status":"completed"}),
            json!({"sessionUpdate":"tool_call_update", "toolCallId":"two"}),
            json!({"sessionUpdate":"tool_call"}),
            json!({"sessionUpdate":"tool_call", "toolCallId":""}),
            json!({"sessionUpdate":"tool_call_update"}),
            json!({"sessionUpdate":"agent_message_chunk","messageId":"earlier","content":{"text":"not this"}}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"text":"or this"}}),
            json!({"sessionUpdate":"agent_message_chunk","messageId":"last","content":{"text":"final "}}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"text":"reply"}}),
            json!({"sessionUpdate":"notice","title":"advisory"}),
        ] {
            hub.push("peer", Event::Update { update });
        }
        turn_end(&hub, "peer", "end_turn");
        echo(&hub, "peer", "next");
        turn_end(&hub, "peer", "cancelled");
        let summary = hub.hot_turn_summary("peer", seq).unwrap();
        assert_eq!(summary.stop_reason, "end_turn");
        assert_eq!(summary.tool_calls, 4);
        assert_eq!(summary.final_text, "final reply");
        assert_eq!(
            summary.final_text,
            hub.managed_turn("peer", seq).unwrap().final_text
        );
        let mut sessions = hub.inner.sessions.lock();
        let session = sessions.get_mut("peer").unwrap();
        session.log.retain(|entry| entry.seq > seq);
        session.reached_start = false;
        drop(sessions);
        assert!(hub.hot_turn_summary("peer", seq).is_none());
    }

    #[tokio::test]
    async fn a_prompt_is_bound_to_its_own_turn() {
        let hub = hub_with("peer", "codex");
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        hub.set_status("peer", Status::Busy, None);
        hub.submit(
            "peer",
            "a".into(),
            vec![],
            Some("op-a".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        hub.submit(
            "peer",
            "b".into(),
            vec![],
            Some("op-b".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert_eq!(hub.prompt_progress("peer", "op-a"), PromptProgress::Queued);
        assert_eq!(
            hub.prompt_progress("peer", "other"),
            PromptProgress::Unknown
        );
        assert_eq!(hub.prompt_progress("gone", "op-a"), PromptProgress::Gone);
        // The earlier turn ends; A is dispatched and runs.
        hub.set_status("peer", Status::Running, None);
        assert!(rx.try_recv().is_ok());
        assert_eq!(hub.prompt_progress("peer", "op-a"), PromptProgress::Running);
        hub.set_status("peer", Status::Busy, None);
        echo(&hub, "peer", "op-a");
        assert_eq!(hub.prompt_progress("peer", "op-a"), PromptProgress::Running);
        turn_end(&hub, "peer", "end_turn");
        hub.set_status("peer", Status::Running, None);
        let PromptProgress::Finished { stop_reason, .. } = hub.prompt_progress("peer", "op-a")
        else {
            panic!("A finished");
        };
        assert_eq!(stop_reason, "end_turn");
        // B drains at once and then crashes: A's result does not change.
        assert!(rx.try_recv().is_ok());
        hub.set_status("peer", Status::Busy, None);
        echo(&hub, "peer", "op-b");
        hub.set_status("peer", Status::Crashed, None);
        assert!(matches!(
            hub.prompt_progress("peer", "op-a"),
            PromptProgress::Finished { .. }
        ));
        assert_eq!(
            hub.prompt_progress("peer", "op-b"),
            PromptProgress::Stopped(Status::Crashed)
        );
    }

    #[test]
    fn a_block_steered_into_the_turn_does_not_end_it() {
        let hub = hub_with("peer", "codex");
        hub.set_status("peer", Status::Busy, None);
        echo(&hub, "peer", "op-a");
        hub.push_tagged(
            "peer",
            Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "user_message_chunk",
                    "content": {"type": "text", "text": "also check the tests"},
                    "_meta": {"cowboyDelivery": "current_turn"}
                }),
            },
            Some("op-steer".to_owned()),
        );
        assert_eq!(hub.prompt_progress("peer", "op-a"), PromptProgress::Running);
        turn_end(&hub, "peer", "end_turn");
        hub.set_status("peer", Status::Running, None);
        assert!(matches!(
            hub.prompt_progress("peer", "op-a"),
            PromptProgress::Finished { .. }
        ));
        // A later prompt (not steered) still marks an unfinished turn interrupted.
        hub.set_status("peer", Status::Busy, None);
        echo(&hub, "peer", "op-b");
        echo(&hub, "peer", "op-c");
        assert_eq!(
            hub.prompt_progress("peer", "op-b"),
            PromptProgress::Stopped(Status::Interrupted)
        );
    }

    #[test]
    fn a_withdrawn_prompt_is_unknown() {
        let hub = hub_with("peer", "codex");
        hub.set_status("peer", Status::Busy, None);
        hub.submit(
            "peer",
            "land it".into(),
            vec![],
            Some("op-1".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(hub.remove_queued_by_cmid("peer", "op-1"));
        assert_eq!(hub.prompt_progress("peer", "op-1"), PromptProgress::Unknown);
    }

    #[tokio::test]
    async fn durable_peer_notice_acks_its_queue_row_even_after_a_bare_dispatch_record() {
        use crate::prompt_origin::{DeliveryOrigin, PromptDispatchRecord};

        let (sink, mut writes) =
            StoreSink::channel(64, std::sync::Arc::new(PersistenceHealth::default()));
        let hub = Hub::with_store(Some(sink));
        hub.create_local_session(
            "sender".into(),
            "codex".into(),
            "/tmp".into(),
            "Sender".into(),
            SessionOrigin::Web,
            false,
        );
        hub.set_status("sender", Status::Running, None);
        let (dispatch, mut dispatched) = tokio::sync::mpsc::channel(4);
        hub.set_dispatch_tx(dispatch);
        let cmid = "session-notice:executor:brief";
        let origin = DeliveryOrigin::cowboy("session_notice");
        hub.hydrate_prompt_dispatches(vec![PromptDispatchRecord {
            session_id: "sender".into(),
            cmid: cmid.into(),
            origin: origin.clone(),
            trigger: origin,
            dispatched_at_ms: 100,
            undelivered_retired: false,
            dispatch_seq: 1,
        }]);

        let _lock = hub.pending_commit_lock("sender").await;
        hub.inner
            .notice_claims
            .lock()
            .in_flight_pending_commits
            .insert(
                "sender".into(),
                super::super::hub_managed_calls::DeferredPendingFlush::default(),
            );
        assert!(
            hub.queue_durable_peer_notice("sender", None, cmid, "done")
                .is_none()
        );
        assert!(
            hub.queue_and_drafts("sender", |_| true)
                .unwrap()
                .0
                .is_empty()
        );
        hub.inner
            .notice_claims
            .lock()
            .in_flight_pending_commits
            .remove("sender");

        for accepted in [false, true] {
            let mut write = hub
                .queue_durable_peer_notice("sender", None, cmid, "done")
                .unwrap();
            assert!(dispatched.try_recv().is_err());
            assert!(matches!(
                write.ack.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ));
            let (queue, ack_id) = loop {
                let message = writes.recv().await.unwrap();
                if let StoreWrite::UpdatePending {
                    queue,
                    ack_id: Some(ack_id),
                    ..
                } = message
                {
                    break (queue, ack_id);
                }
            };
            assert_eq!(queue.len(), 1);
            assert_eq!(queue[0].cmid.as_deref(), Some(cmid));
            assert_eq!(queue[0].id, write.row_id);
            hub.store_ack_sink().complete(ack_id, Ok(accepted));
            assert_eq!(write.ack.await.unwrap().unwrap(), accepted);
        }
        assert_eq!(hub.queue_and_drafts("sender", |_| true).unwrap().0.len(), 1);
    }

    #[tokio::test]
    async fn a_peer_notice_queues_once_for_every_provider() {
        for provider in ["codex", "antigravity"] {
            let hub = hub_with("sender", provider);
            hub.set_status("sender", Status::Busy, None);
            assert!(hub.submit_peer_notice("sender", "peer:op-1", "done".into()));
            assert!(!hub.submit_peer_notice("sender", "peer:op-1", "done".into()));
            assert!(!hub.submit_peer_notice("missing", "peer:op-1", "done".into()));
            let (queue, drafts) = hub.queue_and_drafts("sender", |_| true).unwrap();
            assert_eq!(queue.len(), 1, "{provider}");
            assert!(drafts.is_empty(), "{provider}");
        }
        assert!(!Hub::is_authored_cmid("session-notice:peer:op-1"));
    }
}
