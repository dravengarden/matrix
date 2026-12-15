//! ACP side questions have no prompt, turn, transcript or queue lifetime.
use super::{
    Agent, AgentCommand, Arc, ClientState, Error, ErrorCode, HashMap, JsonRpcNotification,
    JsonRpcRequest, JsonRpcResponse, Meta, SessionId, SessionProtocol, WireConnection,
};
use crate::runtime_wire::{BtwCapabilities as Caps, BtwEventPayload as Event, BtwExchange};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
enum Backend {
    Standard(Caps),
    Grok,
}

impl Backend {
    fn discover(agent: Option<&Meta>, meta: Option<&Meta>) -> Option<Self> {
        if let Some(v) = agent.and_then(|m| m.get("cowboy/sideQuestion")) {
            return (v["version"] == 1).then_some(Self::Standard(Caps {
                supported: true,
                streaming: v["streaming"].as_bool()?,
                multi_turn: v["multiTurn"].as_bool()?,
                cancel: v["cancel"].as_bool()?,
                promote_native: v["promote"].as_bool()?,
            }));
        }
        meta.is_some_and(|m| m.get("grokShell") == Some(&Value::Bool(true)))
            .then_some(Self::Grok)
    }
    fn caps(self) -> Caps {
        match self {
            Self::Standard(c) => c,
            Self::Grok => Caps {
                supported: true,
                streaming: false,
                multi_turn: true,
                cancel: false,
                promote_native: false,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[request(method = "_session/side_question", response = SideReply)]
#[serde(rename_all = "camelCase")]
struct Ask {
    session_id: SessionId,
    request_id: String,
    conversation_id: String,
    question: String,
    history: Vec<BtwExchange>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
#[serde(rename_all = "camelCase")]
struct SideReply {
    request_id: String,
    conversation_id: String,
    answer: String,
    #[serde(default)]
    synthetic: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[request(method = "_session/side_question/cancel", response = CancelResult)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_field_names)] // ACP requires all three IDs.
struct Cancel {
    session_id: SessionId,
    request_id: String,
    conversation_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
struct CancelResult {
    cancelled: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[request(method = "_session/side_question/discard", response = DiscardResult)]
#[serde(rename_all = "camelCase")]
struct Discard {
    session_id: SessionId,
    conversation_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
struct DiscardResult {
    discarded: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[request(method = "_x.ai/btw", response = GrokResult)]
#[serde(rename_all = "camelCase")]
struct GrokAsk {
    session_id: SessionId,
    question: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
struct GrokResult {
    #[serde(flatten)]
    fields: Meta,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcNotification)]
#[notification(method = "_session/side_question/update")]
#[serde(rename_all = "camelCase")]
pub(super) struct Update {
    session_id: SessionId,
    request_id: String,
    conversation_id: String,
    kind: String,
    text: Option<String>,
    status: Option<String>,
}

#[derive(Default)]
pub(super) struct Live {
    backend: Option<Backend>,
    native: Option<SessionId>,
    // Pointer identity fences late completions after discard or cancellation.
    active: HashMap<(String, String), Arc<()>>,
}

pub(super) fn initialize(
    state: &ClientState,
    protocol: &SessionProtocol,
    native: &SessionId,
) -> Option<Caps> {
    let backend = if state.sink.session_is_managed_read_only(&state.session_id) {
        None
    } else {
        match protocol {
            SessionProtocol::V1(init) => {
                Backend::discover(init.agent_capabilities.meta.as_ref(), init.meta.as_ref())
            }
            SessionProtocol::V2(init, _) => {
                Backend::discover(init.capabilities.meta.as_ref(), init.meta.as_ref())
            }
        }
    };
    *state.btw.lock() = Live {
        backend,
        native: Some(native.clone()),
        ..Live::default()
    };
    backend.map(Backend::caps)
}

pub(super) fn update(state: &ClientState, update: Update) {
    let key = (update.conversation_id, update.request_id);
    let live = state.btw.lock();
    if live.native.as_ref() != Some(&update.session_id) || !live.active.contains_key(&key) {
        return;
    }
    let event = match (update.kind.as_str(), update.text, update.status) {
        ("delta", Some(text), _) if live.backend.is_some_and(|b| b.caps().streaming) => {
            Event::Delta { text }
        }
        ("status", _, Some(status)) if matches!(status.as_str(), "started" | "retrying") => {
            Event::Status { status }
        }
        _ => return,
    };
    emit(state, &key, event);
}

fn emit(state: &ClientState, key: &(String, String), event: Event) {
    state
        .sink
        .btw_event(&state.session_id, &key.1, &key.0, event);
}
fn failure(message: &str) -> Event {
    Event::Error {
        message: message.into(),
    }
}

fn grok_question(history: &[BtwExchange], question: &str) -> String {
    use std::fmt::Write as _;
    let mut input = String::new();
    for item in history {
        let _ = writeln!(input, "Q: {}\nA: {}", item.question, item.answer);
    }
    if !history.is_empty() {
        input.push_str("Q: ");
    }
    input.push_str(question);
    input
}

async fn ask(cx: &WireConnection<Agent>, backend: Backend, request: Ask) -> Result<Event, Error> {
    match backend {
        Backend::Standard(_) => {
            let expected = (request.request_id.clone(), request.conversation_id.clone());
            let reply = cx.send_request(request).block_task().await?;
            if (reply.request_id, reply.conversation_id) != expected {
                return Ok(failure("Mismatched side question response"));
            }
            Ok(Event::Completed {
                answer: reply.answer,
                synthetic: reply.synthetic,
            })
        }
        Backend::Grok => {
            let result = cx
                .send_request(GrokAsk {
                    session_id: request.session_id,
                    question: grok_question(&request.history, &request.question),
                })
                .block_task()
                .await?;
            let answer = ["answer", "text", "response"].iter().find_map(|k| {
                result
                    .fields
                    .get(*k)?
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
            });
            Ok(answer.map_or_else(
                || failure("Grok returned no side answer"),
                |s| Event::Completed {
                    answer: s.into(),
                    synthetic: false,
                },
            ))
        }
    }
}

fn start_ask(
    state: Arc<ClientState>,
    cx: &WireConnection<Agent>,
    backend: Option<Backend>,
    request: Ask,
) -> Result<(), Error> {
    let connection = cx.clone();
    let key = (request.conversation_id.clone(), request.request_id.clone());
    let Some(backend) = backend.filter(|b| request.history.is_empty() || b.caps().multi_turn)
    else {
        emit(&state, &key, failure("Side question unsupported"));
        return Ok(());
    };
    let token = Arc::new(());
    {
        let mut live = state.btw.lock();
        if live.active.contains_key(&key) {
            return Ok(());
        }
        if live.active.len() >= 8 {
            emit(&state, &key, failure("Too many active side questions"));
            return Ok(());
        }
        live.active.insert(key.clone(), token.clone());
    }
    emit(&state, &key, Event::Started);
    cx.spawn(async move {
        let result =
            tokio::time::timeout(Duration::from_mins(5), ask(&connection, backend, request)).await;
        let mut live = state.btw.lock();
        if live
            .active
            .get(&key)
            .is_some_and(|t| Arc::ptr_eq(t, &token))
        {
            live.active.remove(&key);
            let event = match result {
                Ok(Ok(event)) => event,
                Ok(Err(e)) if e.code == ErrorCode::METHOD_NOT_FOUND => {
                    live.backend = None;
                    state.sink.btw_capabilities(&state.session_id, None);
                    failure("Side question unsupported")
                }
                Ok(Err(_)) => failure("Side question failed"),
                Err(_) => failure("Side question timed out"),
            };
            emit(&state, &key, event);
        }
        Ok(())
    })
}

// Register synchronously so a following cancel/discard sees the request even
// when the connection executor has not yet polled the ask task.
pub(super) fn dispatch(
    state: &Arc<ClientState>,
    cx: &WireConnection<Agent>,
    native: &SessionId,
    cmd: AgentCommand,
) -> Result<(), Error> {
    let state = Arc::clone(state);
    let connection = cx.clone();
    let session_id = native.clone();
    let backend = state.btw.lock().backend;
    match cmd {
        AgentCommand::BtwAsk {
            request_id,
            conversation_id,
            question,
            history,
            ..
        } => start_ask(
            state,
            cx,
            backend,
            Ask {
                session_id,
                request_id,
                conversation_id,
                question,
                history,
            },
        ),
        AgentCommand::BtwCancel {
            request_id,
            conversation_id,
            ..
        } => {
            let key = (conversation_id.clone(), request_id.clone());
            let Some(token) = state.btw.lock().active.get(&key).cloned() else {
                return Ok(());
            };
            if !backend.is_some_and(|b| b.caps().cancel) {
                emit(&state, &key, failure("Side cancellation unsupported"));
                return Ok(());
            }
            cx.spawn(async move {
                let request = Cancel {
                    session_id,
                    request_id,
                    conversation_id,
                };
                let result = tokio::time::timeout(
                    Duration::from_secs(20),
                    connection.send_request(request).block_task(),
                )
                .await;
                let mut live = state.btw.lock();
                if live
                    .active
                    .get(&key)
                    .is_some_and(|t| Arc::ptr_eq(t, &token))
                {
                    if matches!(result, Ok(Ok(CancelResult { cancelled: true }))) {
                        live.active.remove(&key);
                        emit(&state, &key, Event::Cancelled);
                    } else {
                        emit(&state, &key, failure("Side cancellation was not confirmed"));
                    }
                }
                Ok(())
            })
        }
        AgentCommand::BtwDiscard {
            conversation_id, ..
        } => {
            state
                .btw
                .lock()
                .active
                .retain(|(id, _), _| *id != conversation_id);
            if !matches!(backend, Some(Backend::Standard(_))) {
                return Ok(());
            }
            cx.spawn(async move {
                let request = Discard {
                    session_id,
                    conversation_id: conversation_id.clone(),
                };
                let result = tokio::time::timeout(
                    Duration::from_secs(20),
                    connection.send_request(request).block_task(),
                )
                .await;
                if !matches!(result, Ok(Ok(DiscardResult { discarded: true }))) {
                    emit(
                        &state,
                        &(conversation_id, String::new()),
                        failure("Side discard was not confirmed"),
                    );
                }
                Ok(())
            })
        }
        _ => unreachable!("side question command"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn btw_capabilities_require_a_valid_advertisement() {
        let grok = json!({"grokShell":true});
        let standard = json!({"cowboy/sideQuestion":{"version":1,"streaming":true,"multiTurn":true,"cancel":true,"promote":false}});
        assert!(Backend::discover(None, None).is_none());
        assert!(
            Backend::discover(standard.as_object(), grok.as_object())
                .unwrap()
                .caps()
                .streaming
        );
        assert!(
            !Backend::discover(None, grok.as_object())
                .unwrap()
                .caps()
                .cancel
        );
        assert!(
            Backend::discover(
                json!({"cowboy/sideQuestion":{"version":2}}).as_object(),
                grok.as_object()
            )
            .is_none()
        );
        assert_eq!(
            grok_question(
                &[BtwExchange {
                    question: "why".into(),
                    answer: "because".into()
                }],
                "more"
            ),
            "Q: why\nA: because\nQ: more"
        );
    }
}
