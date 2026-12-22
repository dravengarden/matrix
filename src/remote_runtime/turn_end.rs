//! Turn endings, observed for account controls: the Controller maps a
//! named-only session's ending to its account's state
//! (`docs/antigravity-real-accounts-design.md`, "Revision 5 simplification").
//! An ending is a signal about the account only; nothing is correlated to a
//! delivery, reserved or settled by it.
use super::{RemoteRuntime, Shared};
use crate::runtime_wire::{CoreCommand, RuntimeEvent};
use std::sync::Arc;

/// One turn ending of a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnEnd {
    pub session_id: String,
    pub stop_reason: String,
    /// Confirmed effective model captured when this turn was dispatched (`None`
    /// when unknown/unconfirmed, causing conservative account-wide scoping).
    pub model: Option<String>,
    /// The credential generation its worker was launched with.
    pub auth_generation: Option<u64>,
}

/// Observes every turn ending before it is projected into the Hub.
pub type Listener = Arc<dyn Fn(TurnEnd) + Send + Sync>;

impl RemoteRuntime {
    pub fn set_turn_end_listener(&self, listener: Listener) {
        *self.shared.turn_ends.lock() = Some(listener);
    }
}

/// A projected worker event: a `TurnEnded` retires its prompt.
pub(super) fn ended(shared: &Shared, session: &str, event: &RuntimeEvent) {
    if let RuntimeEvent::TurnEnded { turn_id, .. } = event {
        acknowledge_prompt_finish(shared, session, turn_id);
    }
}

/// Report a turn ending of an admitted worker epoch to the listener (account
/// signals), whether or not the session projects it now (a reset does not).
pub(super) fn signal(shared: &Shared, session: &str, event: &RuntimeEvent) {
    if let RuntimeEvent::TurnEnded {
        turn_id,
        stop_reason,
        ..
    } = event
    {
        let model = shared
            .in_flight_prompts
            .lock()
            .take_turn_model(session, turn_id);
        let listener = shared.turn_ends.lock().clone();
        if let Some(listener) = listener {
            listener(TurnEnd {
                session_id: session.to_owned(),
                stop_reason: stop_reason.clone(),
                model,
                auth_generation: super::native_donor::launch_generation(shared, session, None),
            });
        }
    }
}

/// Report a worker that ended because its sign-in was rejected before any
/// turn could end with that error. The listener sees it as a failed turn.
pub(super) fn signal_rejected_login(
    shared: &Shared,
    session: &str,
    detail: &str,
    auth_generation: u64,
) {
    let listener = shared.turn_ends.lock().clone();
    if let Some(listener) = listener {
        listener(TurnEnd {
            session_id: session.to_owned(),
            stop_reason: format!("error: {detail}"),
            model: None,
            auth_generation: Some(auth_generation),
        });
    }
}

// Completion proves admission when the separate CommandAck was lost. Start
// events and active snapshots precede the fallible ACP send and cannot prove it.
fn acknowledge_prompt_finish(shared: &Shared, session: &str, turn: &str) {
    let admitted = {
        let mut pending = shared.pending.lock();
        let key = pending.iter().find_map(|(key, command)| match command {
            CoreCommand::Prompt {
                session_id,
                turn_id,
                ..
            } if session_id == session && turn_id == turn => Some(key.clone()),
            _ => None,
        });
        key.and_then(|key| pending.remove(&key).map(|command| (key, command)))
    };
    if let Some((key, command)) = admitted {
        shared.sent.lock().remove(&key);
        if let CoreCommand::Prompt {
            trace: Some(trace), ..
        } = command
            && let Some((_, telemetry)) = shared.telemetry.lock().as_ref()
        {
            telemetry.finish_delivery_trace(&trace, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Hub;

    #[tokio::test]
    async fn a_turn_end_retires_its_prompt_and_reaches_the_listener() {
        let hub = Hub::new();
        let runtime = RemoteRuntime::for_test(hub, Vec::new());
        let seen = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        runtime.set_turn_end_listener(Arc::new(move |end| sink.lock().push(end)));
        runtime.prompt_traced("s", Vec::new(), Some("c1".into()), None);
        let turn = runtime
            .pending_for_test()
            .into_iter()
            .find_map(|command| match command {
                CoreCommand::Prompt { turn_id, .. } => Some(turn_id),
                _ => None,
            })
            .unwrap();
        let event = RuntimeEvent::TurnEnded {
            turn_id: turn,
            stop_reason: "EndTurn".into(),
            usage: None,
        };
        // The listener is told even when the ending is not projected (a
        // reset); retiring the prompt belongs to the projection.
        signal(&runtime.shared, "s", &event);
        assert!(!runtime.pending_for_test().is_empty());
        ended(&runtime.shared, "s", &event);
        assert!(runtime.pending_for_test().is_empty());
        assert_eq!(
            *seen.lock(),
            [TurnEnd {
                session_id: "s".into(),
                stop_reason: "EndTurn".into(),
                model: None,
                auth_generation: None,
            }]
        );
    }

    #[tokio::test]
    async fn cold_turn_captures_model_confirmed_after_queueing() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "antigravity".into(),
            "/tmp".into(),
            "t".into(),
            crate::core::SessionOrigin::Api,
            false,
        );
        let _ =
            hub.set_config_preference("s", "model".into(), serde_json::json!("claude-opus-5-5"));
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        let seen = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        runtime.set_turn_end_listener(Arc::new(move |end| sink.lock().push(end)));
        runtime.prompt_traced("s", Vec::new(), Some("c1".into()), None);
        let (turn_id, command_id) = runtime
            .pending_for_test()
            .into_iter()
            .find_map(|command| match command {
                CoreCommand::Prompt {
                    turn_id,
                    command_id,
                    ..
                } => Some((turn_id, command_id)),
                _ => None,
            })
            .unwrap();
        hub.set_config_options(
            "s",
            serde_json::json!([
                {"id": "model", "currentValue": "claude-opus-5-5", "options": [{"value": "claude-opus-5-5", "name": "Claude"}]}
            ]),
        );
        super::super::prompt_tracking::observe_worker_event(
            &runtime.shared,
            "s",
            &RuntimeEvent::TurnStarted {
                turn_id: turn_id.clone(),
                command_id,
            },
        );
        signal(
            &runtime.shared,
            "s",
            &RuntimeEvent::TurnEnded {
                turn_id,
                stop_reason: "rate_limited".into(),
                usage: None,
            },
        );
        assert_eq!(seen.lock()[0].model.as_deref(), Some("claude-opus-5-5"));
    }

    #[tokio::test]
    async fn turn_end_carries_the_model_confirmed_at_dispatch_across_mid_turn_switches() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".into(),
            "antigravity".into(),
            "/tmp".into(),
            "t".into(),
            crate::core::SessionOrigin::Api,
            false,
        );
        let _ =
            hub.set_config_preference("s", "model".into(), serde_json::json!("claude-opus-5-5"));
        hub.set_config_options(
            "s",
            serde_json::json!([{
                "id": "model",
                "currentValue": "claude-opus-5-5",
                "options": [
                    {"value": "claude-opus-5-5", "name": "Claude"},
                    {"value": "gemini-4-neon", "name": "Gemini"}
                ]
            }]),
        );
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        let seen = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        runtime.set_turn_end_listener(Arc::new(move |end| sink.lock().push(end)));
        runtime.prompt_traced("s", Vec::new(), Some("c1".into()), None);
        let turn = runtime
            .pending_for_test()
            .into_iter()
            .find_map(|command| match command {
                CoreCommand::Prompt { turn_id, .. } => Some(turn_id),
                _ => None,
            })
            .unwrap();
        // Echo user_message_chunk and switch model mid-turn to Gemini.
        super::super::prompt_tracking::observe_worker_event(
            &runtime.shared,
            "s",
            &RuntimeEvent::Update {
                update: serde_json::json!({"sessionUpdate": "user_message_chunk"}),
                cmid: Some("c1".into()),
            },
        );
        hub.set_config_options(
            "s",
            serde_json::json!([{"id": "model", "currentValue": "gemini-4-neon"}]),
        );
        let event = RuntimeEvent::TurnEnded {
            turn_id: turn,
            stop_reason: "rate_limited".into(),
            usage: None,
        };
        signal(&runtime.shared, "s", &event);
        assert_eq!(
            *seen.lock(),
            [TurnEnd {
                session_id: "s".into(),
                stop_reason: "rate_limited".into(),
                model: Some("claude-opus-5-5".into()),
                auth_generation: None,
            }]
        );
    }
}
