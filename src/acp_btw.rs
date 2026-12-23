//! ACP side questions have no prompt, turn, transcript or queue lifetime.
use super::{
    Agent, AgentCommand, Arc, ClientState, Error, ErrorCode, HashMap, JsonRpcNotification,
    JsonRpcRequest, JsonRpcResponse, Meta, SessionId, SessionProtocol, WireConnection,
};
use crate::runtime_wire::{
    BtwCapabilities as Caps, BtwErrorCause, BtwEventPayload as Event, BtwExchange,
    MAX_BTW_CAUSE_CHARS,
};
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
        cause: None,
    }
}

const UNSUPPORTED: &str = "Side questions do not work in this session.";

/// A plain reason where the provider's error names one.
fn reason(code: ErrorCode, detail: &str) -> &'static str {
    let detail = detail.to_ascii_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| detail.contains(word));
    if code == ErrorCode::METHOD_NOT_FOUND || says(&["owned by matrix"]) {
        UNSUPPORTED
    } else if code == ErrorCode::AUTH_REQUIRED
        || says(&["authentication", "unauthorized", "log in", "/login"])
    {
        "This provider needs you to sign in again."
    } else if says(&[
        "usage limit",
        "rate limit",
        "rate_limit",
        "too many requests",
    ]) {
        "The usage limit is reached. Try again later."
    } else if code == ErrorCode::RESOURCE_NOT_FOUND
        || says(&["session not found", "open session", "no active session"])
    {
        "This session is not running now."
    } else {
        "The provider could not answer."
    }
}

/// The provider's own words without the asker's: an adapter may echo the
/// question or an earlier answer in its error.
fn scrub(error: &str, private: &[String]) -> String {
    let mut lines: Vec<&str> = private
        .iter()
        .flat_map(|text| text.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    lines.sort_unstable_by_key(|line| std::cmp::Reverse(line.len()));
    let mut text = error.to_owned();
    for line in lines {
        let mut kept = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some(at) = rest.find(line) {
            let end = at + line.len();
            // "hi" is private as a word, not inside "this".
            let inside = rest[..at]
                .chars()
                .next_back()
                .or_else(|| kept.chars().next_back())
                .is_some_and(char::is_alphanumeric)
                || rest[end..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphanumeric);
            kept.push_str(&rest[..at]);
            kept.push_str(if inside { line } else { "[text]" });
            rest = &rest[end..];
        }
        kept.push_str(rest);
        text = kept;
    }
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_BTW_CAUSE_CHARS)
        .collect()
}

fn refusal(error: &Error, private: &[String]) -> Event {
    let details = error
        .data
        .as_ref()
        .and_then(|data| data.get("details").unwrap_or(data).as_str())
        .unwrap_or_default();
    let detail = scrub(&format!("{} {details}", error.message), private);
    Event::Error {
        message: reason(error.code, &detail).into(),
        cause: Some(BtwErrorCause {
            code: error.code.into(),
            detail,
        }),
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
                return Ok(failure("The answer did not match the question."));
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
                || failure("The provider returned no answer."),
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
        emit(&state, &key, failure(UNSUPPORTED));
        return Ok(());
    };
    let token = Arc::new(());
    {
        let mut live = state.btw.lock();
        if live.active.contains_key(&key) {
            return Ok(());
        }
        if live.active.len() >= 8 {
            emit(
                &state,
                &key,
                failure("Too many side questions are running."),
            );
            return Ok(());
        }
        live.active.insert(key.clone(), token.clone());
    }
    emit(&state, &key, Event::Started);
    let private: Vec<String> = std::iter::once(request.question.clone())
        .chain(
            request
                .history
                .iter()
                .flat_map(|item| [item.question.clone(), item.answer.clone()]),
        )
        .collect();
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
                Ok(Err(error)) => {
                    let event = refusal(&error, &private);
                    if matches!(&event, Event::Error { message, .. } if message == UNSUPPORTED) {
                        live.backend = None;
                        state.sink.btw_capabilities(&state.session_id, None);
                    }
                    event
                }
                Err(_) => failure("No answer came within five minutes."),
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
                emit(
                    &state,
                    &key,
                    failure("This provider cannot stop a side question."),
                );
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
                        emit(
                            &state,
                            &key,
                            failure("The provider did not confirm the stop."),
                        );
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
    fn btw_refusal_names_the_reason_and_keeps_the_question_private() {
        let refuse = |code: i32, data: &str, question: &str| {
            let error: Error = serde_json::from_value(
                json!({"code": code, "message": "Internal error", "data": {"details": data}}),
            )
            .unwrap();
            match refusal(&error, &[question.to_owned()]) {
                Event::Error {
                    message,
                    cause: Some(cause),
                } => (message, cause),
                other => panic!("{other:?}"),
            }
        };
        let (message, cause) = refuse(-32603, "Execution configuration is owned by Matrix", "hi");
        assert_eq!(message, UNSUPPORTED);
        assert_eq!(cause.code, -32603);
        assert_eq!(
            cause.detail,
            "Internal error Execution configuration is owned by Matrix"
        );
        for (code, data, part) in [
            (-32601, "", "do not work"),
            (-32000, "", "sign in"),
            (-32603, "You hit your usage limit", "usage limit"),
            (-32603, "Session not found", "not running"),
            (-32603, "pipe broke", "could not answer"),
        ] {
            assert!(refuse(code, data, "q").0.contains(part), "{data}");
        }
        let (_, cause) = refuse(-32603, "this failed on\n\"hi\" hi", "hi");
        assert_eq!(
            cause.detail,
            "Internal error this failed on \"[text]\" [text]"
        );
        let (_, cause) = refuse(-32603, &"x".repeat(5000), "why\nsecret plan");
        assert_eq!(cause.detail.chars().count(), MAX_BTW_CAUSE_CHARS);
        let (_, cause) = refuse(-32603, "bad input: secret plan!", "why\nsecret plan");
        assert!(!cause.detail.contains("secret plan"));
    }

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
