//! Live requests are independent of the bounded transcript and read/unread state.
//! The rules live in [`crate::matrix_session_rules::attention`]; this file feeds them
//! transcript events and publishes what they decide.
use super::rule_inputs::rule_now;
use super::{Event, Hub, Status};
use crate::matrix_session_rules::attention::{Attention, Command, State, Summary, describe};
use crate::matrix_session_rules::{Rules, settled};
use serde_json::{Value, json};

pub use crate::model::SessionAttention;

fn command(event: &Event) -> Option<Command> {
    match event {
        Event::PermissionRequest {
            request_id,
            tool_call,
            options,
        } => Some(Command::request(request_id, tool_call, options)),
        Event::PermissionResolved { request_id, .. } => Some(Command::Resolve {
            id: request_id.clone(),
        }),
        Event::TurnEnd { .. } => Some(Command::TurnEnded),
        Event::Lifecycle {
            status: Status::Exited | Status::Crashed | Status::Interrupted,
            ..
        } => Some(Command::AllGone),
        Event::Update { update }
            if update["sessionUpdate"] == crate::context_rollover::CLEAR_UPDATE =>
        {
            Some(Command::AllGone)
        }
        Event::Update { update } => Command::from_update(update),
        _ => None,
    }
}

/// Apply one command; reports whether the pending inputs changed.
fn apply(state: &mut State, command: Command) -> bool {
    let outcome = settled(Attention::decide(state, command, rule_now()));
    *state = outcome.state;
    !outcome.events.is_empty()
}

/// Whether the pending input projection changed, even if the summary
/// counts are unchanged (a request id may be reused with new details).
pub(super) fn observe(state: &mut State, event: &Event) -> bool {
    command(event).is_some_and(|command| apply(state, command))
}

pub(super) fn summary(state: &State) -> SessionAttention {
    let Summary {
        approvals,
        questions,
        other,
    } = state.summary();
    SessionAttention {
        approvals,
        questions,
        other,
    }
}

pub(super) fn restored(
    log: &[super::Envelope],
    runtime: Option<&super::WorkerSnapshot>,
    meta: &mut super::SessionMeta,
) -> State {
    let mut pending = State::default();
    if let Some(worker) = runtime
        && !matches!(
            worker.state,
            super::WorkerState::Exited | super::WorkerState::Crashed
        )
    {
        for envelope in log {
            observe(&mut pending, &envelope.event);
        }
        let ids = worker.pending_permissions.clone();
        apply(&mut pending, Command::Reconcile { ids });
    }
    meta.attention = summary(&pending);
    pending
}

impl Hub {
    /// Ids of the session's pending requests for the human: tool approvals
    /// (including requests whose kind left the hot tail) and in-session
    /// questions. Presentation only, never approval authority.
    #[must_use]
    pub fn pending_attention_ids(&self, session_id: &str) -> Option<(Vec<String>, Vec<String>)> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(session_id)?;
        let mut approvals = Vec::new();
        let mut questions = Vec::new();
        for (id, question) in session.pending_actions.requests() {
            if question {
                questions.push(id.to_owned());
            } else {
                approvals.push(id.to_owned());
            }
        }
        Some((approvals, questions))
    }

    /// Presentation for a delegated-task watch. Do not treat these copies as
    /// answer authority. When a request outlives both the hot tail and the
    /// bounded cache, retain its identity but give it no synthetic choices.
    #[must_use]
    pub fn pending_attention_inputs(&self, session_id: &str) -> Vec<Value> {
        let sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get(session_id) else {
            return Vec::new();
        };
        if matches!(
            session.meta.status,
            Status::Exited | Status::Crashed | Status::Interrupted
        ) {
            return Vec::new();
        }
        let pending = &session.pending_actions;
        pending
            .requests()
            .map(|(id, question)| {
                let mut input = pending
                    .input(id)
                    .cloned()
                    .or_else(|| {
                        session.log.iter().rev().find_map(|row| match &row.event {
                            Event::PermissionRequest {
                                request_id,
                                tool_call,
                                options,
                            } if request_id == id => Some(describe(tool_call, options, question)),
                            _ => None,
                        })
                    })
                    .unwrap_or_else(|| describe(&Value::Null, &Value::Null, question));
                input["kind"] = json!(if question { "question" } else { "permission" });
                input["child"] = json!(session_id);
                input["request_id"] = json!(id);
                input
            })
            .collect()
    }

    /// Correlate an input notification with the pending request, not just an
    /// unanswered row in history. A caller may supply an id read at the exact
    /// sequence in durable history when that row left the hot tail.
    #[must_use]
    pub fn pending_attention_request_at(
        &self,
        session_id: &str,
        seq: u64,
        durable_id: Option<&str>,
    ) -> Option<String> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(session_id)?;
        if matches!(
            session.meta.status,
            Status::Exited | Status::Crashed | Status::Interrupted
        ) {
            return None;
        }
        let id = match session.log.binary_search_by_key(&seq, |row| row.seq) {
            Ok(index) => match &session.log[index].event {
                Event::PermissionRequest { request_id, .. } => request_id.as_str(),
                _ => return None,
            },
            Err(_) => durable_id?,
        };
        if !session.pending_actions.contains(id)
            || session.log.iter().rev().any(|row| row.seq > seq &&
                matches!(&row.event, Event::PermissionRequest { request_id, .. } if request_id == id))
        {
            return None;
        }
        Some(id.to_owned())
    }

    /// Accepted native snapshots restore requests even when their transcript row
    /// has left the hot tail. This is presentation only, never approval authority.
    pub fn reconcile_session_attention(&self, session_id: &str, ids: &[String]) {
        let (changed, inputs_changed) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(session_id) else {
                return;
            };
            // Recover question/tool descriptions from the retained tail after
            // a Controller restart; native ids decide which are still live.
            let mut inputs_changed = false;
            for envelope in session.log.iter().rev() {
                if let Event::PermissionRequest { request_id, .. } = &envelope.event
                    && ids.contains(request_id)
                    && !session.pending_actions.contains(request_id)
                {
                    inputs_changed |= observe(&mut session.pending_actions, &envelope.event);
                }
            }
            inputs_changed |= apply(
                &mut session.pending_actions,
                Command::Reconcile { ids: ids.to_vec() },
            );
            let summary = summary(&session.pending_actions);
            let changed = session.meta.attention != summary;
            session.meta.attention = summary;
            (changed, inputs_changed)
        };
        if changed {
            self.broadcast_session(session_id);
        }
        if inputs_changed {
            self.broadcast_sidebar_parent_inputs(session_id);
        }
    }
}

pub(super) fn prepare_restored_log(
    log: &mut Vec<super::Envelope>,
    status: Status,
    persisted: bool,
    reached_start: &mut bool,
) -> usize {
    for envelope in log.iter_mut() {
        crate::persistence::compact_canonical_tool_output(envelope);
    }
    let mut bytes = log.iter().fold(0usize, |size, envelope| {
        size.saturating_add(super::estimated_envelope_bytes(envelope))
    });
    if persisted
        && super::trim_hot_log(log, &mut bytes, false, super::hot_tail_budget_bytes(status))
    {
        *reached_start = false;
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(id: &str, tool: serde_json::Value) -> Event {
        Event::PermissionRequest {
            request_id: id.into(),
            tool_call: tool,
            options: json!([]),
        }
    }

    #[test]
    fn session_attention_is_in_connect_snapshot_and_not_cleared_by_reading() {
        let hub = Hub::new();
        let meta: super::super::SessionMeta = serde_json::from_value(
            json!({"id":"s", "provider":"codex", "cwd":"/tmp", "title":"Test", "status":"running"}),
        )
        .unwrap();
        assert!(hub.project_persisted_session(meta));
        hub.push("s", request("1", json!({"title":"Shell"})));
        assert_eq!(hub.session_list()[0].attention.approvals, 1);
        let _ = hub.snapshot("s");
        assert_eq!(hub.session_list()[0].attention.approvals, 1);
        hub.push(
            "s",
            Event::PermissionResolved {
                request_id: "1".into(),
                option_id: None,
            },
        );
        assert!(hub.session_list()[0].attention.is_empty());
    }

    #[test]
    fn session_attention_restores_only_requests_still_owned_by_native_worker() {
        use super::super::runtime_reconciliation_tests::{restored_busy, worker_snapshot};
        let hub = Hub::new();
        let mut restored = restored_busy("recover");
        restored.log.push(super::super::Envelope {
            session_id: "recover".into(),
            seq: 0,
            cmid: None,
            event: request(
                "question",
                json!({"rawInput":{"question":"Where?","options":[]}}),
            ),
        });
        let mut worker = worker_snapshot("recover", "epoch");
        worker.pending_permissions = vec!["question".into(), "trimmed".into()];
        hub.restore_with_workers(vec![restored], &[worker]);
        let attention = hub.session_list()[0].attention.clone();
        assert_eq!(attention.questions, 1);
        assert_eq!(attention.other, 1);
        hub.reconcile_session_attention("recover", &[]);
        assert!(hub.session_list()[0].attention.is_empty());
    }

    #[test]
    fn delegated_input_metadata_is_bounded_and_survives_hot_tail_eviction() {
        let health = std::sync::Arc::new(super::super::PersistenceHealth::default());
        let (sink, _writes) = super::super::StoreSink::channel(64, health);
        let hub = Hub::with_store(Some(sink));
        let meta = serde_json::from_value(
            json!({"id":"s", "provider":"codex", "cwd":"/tmp", "title":"Test", "status":"busy"}),
        )
        .unwrap();
        assert!(hub.project_persisted_session(meta));
        let options = json!([
            {"optionId":"once", "name":"Allow once", "kind":"allow_once"},
            {"optionId":"always", "name":"Allow", "kind":"allow_always"},
            {"optionId":"reject", "name":"Deny", "kind":"reject_once"}
        ]);
        hub.push("s", Event::PermissionRequest {
            request_id: "edit".into(),
            tool_call: json!({
                "title":"Write file", "rawInput":{"content":"PRIVATE FILE CONTENT","path":"/tmp/example"},
                "content": [{"type":"text","text":"PRIVATE OUTPUT"}]
            }),
            options: options.clone(),
        });
        let elicitation = json!({
            "mode":"form", "message":"Which?",
            "requestedSchema":{"type":"object","properties":{"answer":{"type":"string"}}}
        });
        hub.push(
            "s",
            Event::PermissionRequest {
                request_id: "question".into(),
                tool_call: json!({"title":"Which?", "_cowboy":{"elicitation":elicitation}}),
                options: options.clone(),
            },
        );
        // The actual hot-tail byte budget evicts both permission events.
        hub.push(
            "s",
            Event::Update {
                update: json!({"sessionUpdate":"agent_message_chunk",
                "content":{"type":"text","text":"x".repeat(crate::model::HOT_TAIL_MAX_BYTES + 1)}}),
            },
        );
        assert!(
            hub.inner.sessions.lock()["s"]
                .log
                .iter()
                .all(|row| { !matches!(row.event, Event::PermissionRequest { .. }) })
        );
        let inputs = hub.pending_attention_inputs("s");
        assert_eq!(inputs.len(), 2);
        assert_eq!(
            inputs[0],
            json!({
                "child":"s","kind":"permission","request_id":"edit",
                "title":"Write file","summary":"Write file\ncontent",
                "options":[
                    {"id":"once","label":"Allow once","kind":"allow_once"},
                    {"id":"always","label":"Allow","kind":"allow_always"},
                    {"id":"reject","label":"Deny","kind":"reject_once"}
                ]
            })
        );
        assert_eq!(inputs[1]["kind"], "question");
        assert_eq!(inputs[1]["elicitation"], elicitation);
        assert!(!inputs[0].to_string().contains("PRIVATE"));
        hub.push(
            "s",
            Event::PermissionResolved {
                request_id: "edit".into(),
                option_id: None,
            },
        );
        assert_eq!(hub.pending_attention_inputs("s").len(), 1);
    }

    #[test]
    fn delegated_input_sequences_do_not_follow_resolved_or_reused_requests() {
        let hub = Hub::new();
        let meta = serde_json::from_value(
            json!({"id":"s", "provider":"codex", "cwd":"/tmp", "title":"Test", "status":"busy"}),
        )
        .unwrap();
        assert!(hub.project_persisted_session(meta));
        hub.push("s", request("1", json!({"title":"First"})));
        let first = hub.last_event_seq("s").unwrap();
        assert_eq!(
            hub.pending_attention_request_at("s", first, None)
                .as_deref(),
            Some("1")
        );
        hub.push(
            "s",
            Event::PermissionResolved {
                request_id: "1".into(),
                option_id: Some("allow".into()),
            },
        );
        assert!(hub.pending_attention_request_at("s", first, None).is_none());
        hub.push("s", request("1", json!({"title":"Second"})));
        assert!(
            hub.pending_attention_request_at("s", first, Some("1"))
                .is_none()
        );
        let second = hub.last_event_seq("s").unwrap();
        assert_eq!(
            hub.pending_attention_request_at("s", second, None)
                .as_deref(),
            Some("1")
        );
        assert_eq!(hub.pending_attention_inputs("s")[0]["title"], "Second");
        hub.push(
            "s",
            Event::TurnEnd {
                stop_reason: "end_turn".into(),
                usage: None,
            },
        );
        assert!(
            hub.pending_attention_request_at("s", second, None)
                .is_none()
        );
    }
}
