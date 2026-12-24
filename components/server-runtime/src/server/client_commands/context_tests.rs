//! Changes of the context a session starts its next prompt with, in both kinds of
//! sessions.
use axum::{
    Json,
    extract::{Extension, Path, State as HttpState},
    http::StatusCode,
};

use super::*;
use crate::{
    server::{actor_commands::UNKNOWN, session_context},
    session_context::{Context as SessionContext, key, read},
};

const LINKED: &str = "linked";

async fn two(provider: &str) -> Desk {
    let desk = Desk::new(provider).await;
    let account = "00000000-0000-4000-8000-000000000001";
    add(&desk.fixture, LINKED, provider, account).await;
    desk
}

pub(super) async fn post<T: serde::de::DeserializeOwned, F: Future<Output = Response>>(
    desk: &Desk,
    session: &str,
    body: Value,
    route: impl FnOnce(
        HttpState<Arc<AppState>>,
        Extension<AuthenticatedProductRequest>,
        Path<String>,
        Json<T>,
    ) -> F,
) -> (StatusCode, String) {
    let auth = AuthenticatedProductRequest {
        principal: desk.principal.clone(),
        caller: RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: desk.hub().observe_product_permissions("owner"),
    };
    let state = HttpState(Arc::clone(&desk.fixture.state));
    let body = Json(serde_json::from_value(body).unwrap());
    let response = route(state, Extension(auth), Path(session.to_owned()), body).await;
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await;
    (status, String::from_utf8(body.unwrap().to_vec()).unwrap())
}

fn context(desk: &Desk, session: &str) -> SessionContext {
    read(desk.hub(), session).unwrap()
}

async fn link(desk: &Desk, session: &str) {
    let revision = context(desk, session).revision;
    let edit = json!({"revision": revision, "sources": [LINKED]});
    let (status, text) = post(desk, session, edit, session_context::set).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(context(desk, session).waiting.len(), 1);
}

async fn send(desk: &Desk, session: &str, operation: &str) -> (StatusCode, String) {
    let revision = context(desk, session).revision;
    let send = json!({"revision": revision, "operation": operation, "text": "read that"});
    post(desk, session, send, session_context::send).await
}

/// The message ID of the prompt that is on its way.
fn on_its_way(desk: &mut Desk, session: &str) -> Option<String> {
    if session == ACTOR {
        return desk.state().sent.and_then(|sent| sent.item.cmid);
    }
    desk.left.try_recv().ok().and_then(|sent| sent.cmid)
}

fn waiting(desk: &Desk, session: &str) -> Vec<Value> {
    let value = desk.value(session);
    let queue = value["queue"].as_array().unwrap().iter();
    queue.map(|row| row["cmid"].clone()).collect()
}

#[tokio::test]
async fn an_open_context_change_lets_only_its_own_message_leave() {
    for provider in ["codex", "claude-code"] {
        for session in [HUB, ACTOR] {
            let mut desk = two(provider).await;
            let hub = desk.hub().clone();

            // Somebody edits it: a prompt waits, also through "Send now".
            let editing = hub.begin_context_edit(session, true).unwrap();
            assert!(hub.begin_context_edit(session, true).is_err());
            assert!(desk.ask(session, &submit("a")).await);
            let id = desk.ids(session, "queue")[0].clone();
            let send_now = json!({"type": "request_send_queued", "id": id, "cmid": "now",
                "issued_ms": now_ms()});
            assert!(desk.ask(session, &send_now).await);
            assert_eq!(on_its_way(&mut desk, session), None, "{provider} {session}");
            assert_eq!(waiting(&desk, session), ["a"]);
            drop(editing);

            // A new agent is chosen, but its first message is not written yet.
            let mut open = SessionContext {
                revision: 2,
                applied_revision: 1,
                ..SessionContext::default()
            };
            let set = |context: &SessionContext| {
                hub.set_setting(key(session), serde_json::to_value(context).unwrap());
            };
            // The Hub sends as soon as the edit ends, so its prompt has left.
            if session == HUB {
                assert_eq!(on_its_way(&mut desk, session).as_deref(), Some("a"));
                continue;
            }
            set(&open);
            goes_on(&mut desk, session).await;
            assert_eq!(on_its_way(&mut desk, session), None);
            // Applied: it goes on.
            open.applied_revision = 2;
            set(&open);
            goes_on(&mut desk, session).await;
            assert_eq!(on_its_way(&mut desk, session).as_deref(), Some("a"));
            // On its way: nobody changes the context under it.
            assert!(hub.begin_context_edit(session, true).is_err());
            desk.host.shutdown().await.unwrap();
        }
    }
}

/// The queue is asked once more, with what the Hub knows now.
async fn goes_on(desk: &mut Desk, session: &str) {
    for paused in [true, false] {
        let pause = json!({"type": "set_paused", "paused": paused});
        assert!(desk.ask(session, &pause).await);
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A message with links goes to the session itself, at once or after the pause.
#[tokio::test]
async fn a_message_with_links_leaves_first_in_both_kinds_of_sessions() {
    for provider in ["codex", "claude-code"] {
        for (session, paused) in [(HUB, false), (ACTOR, false), (HUB, true), (ACTOR, true)] {
            let mut desk = two(provider).await;
            let pause = json!({"type": "set_paused", "paused": paused});
            assert!(desk.ask(session, &pause).await);
            link(&desk, session).await;
            let revision = context(&desk, session).revision;
            let (status, text) = send(&desk, session, "one").await;
            assert_eq!(status, StatusCode::ACCEPTED, "{text}");
            let receipt: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(receipt["state"], "accepted", "{text}");
            if paused {
                assert_eq!(on_its_way(&mut desk, session), None, "{provider} {session}");
                assert_eq!(waiting(&desk, session), ["context-one"]);
                goes_on(&mut desk, session).await;
            }
            let way = on_its_way(&mut desk, session);
            assert_eq!(way.as_deref(), Some("context-one"), "{provider} {session}");
            let after = context(&desk, session);
            assert_eq!(after.injection.unwrap().cmid, "context-one");
            assert_eq!(after.links[0].session_id, LINKED);
            assert!(after.waiting.is_empty());

            // The answer was lost, so the client asks again: one effect.
            let again = json!({"revision": revision, "operation": "one", "text": "read that"});
            let (status, text) = post(&desk, session, again, session_context::send).await;
            assert_eq!(status, StatusCode::ACCEPTED);
            assert!(text.contains("\"accepted\""), "{text}");
            // Another message under the same ID.
            let other = json!({"revision": revision, "operation": "one", "text": "other"});
            let (status, _) = post(&desk, session, other, session_context::send).await;
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(waiting(&desk, session), Vec::<Value>::new());
            assert!(desk.left.try_recv().is_err());
            desk.host.shutdown().await.unwrap();
        }
    }
}

#[tokio::test]
async fn a_message_with_links_that_is_not_stored_is_sent_nowhere() {
    let mut desk = two("claude-code").await;
    link(&desk, ACTOR).await;
    desk.fail(&[Fault::Before, Fault::Before]);
    let (status, text) = send(&desk, ACTOR, "one").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let receipt: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(receipt["state"], "failed");
    assert_eq!(receipt["error"], NOT_STORED);
    assert_eq!(on_its_way(&mut desk, ACTOR), None);
    assert!(desk.left.try_recv().is_err(), "the Hub sent it instead");

    // Nobody knows: nothing else leaves until a person has looked at it.
    desk.fail(&[Fault::Before, Fault::Before, Fault::Gone]);
    let (status, text) = send(&desk, ACTOR, "two").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{text}");
    let receipt: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(receipt["state"], "unknown");
    assert_eq!(receipt["error"], UNKNOWN);
    desk.commands.faults.lock().clear();
    // Every client is refused, as in the Hub, and keeps its text.
    assert!(!desk.ask(ACTOR, &submit("later")).await);
    assert_eq!(on_its_way(&mut desk, ACTOR), None);
    assert_eq!(waiting(&desk, ACTOR), Vec::<Value>::new());
    let (status, _) = send(&desk, ACTOR, "three").await;
    assert_eq!(status, StatusCode::CONFLICT);

    let revision = context(&desk, ACTOR).revision;
    let looked = json!({"revision": revision, "sources": [], "resolve_operation": "two"});
    let (status, text) = post(&desk, ACTOR, looked, session_context::set).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(desk.ask(ACTOR, &submit("later")).await);
    assert_eq!(on_its_way(&mut desk, ACTOR).as_deref(), Some("later"));
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
    desk.host.shutdown().await.unwrap();
}

/// The queue would have to move to a session of the Hub, so the session goes back
/// to the Hub first. Until then nothing is made and nothing moves.
#[tokio::test]
async fn an_actors_session_does_not_start_a_new_agent_itself() {
    let mut desk = two("codex").await;
    let pause = json!({"type": "set_paused", "paused": true});
    assert!(desk.ask(ACTOR, &pause).await);
    assert!(desk.ask(ACTOR, &submit("a")).await);
    let next = json!({"provider": "codex", "provider_account_id": "default",
        "machine_id": "ovh", "cwd": "columbus"});
    let staged = json!({"revision": 2, "applied_revision": 1, "next_agent": next});
    desk.hub().set_setting(key(ACTOR), staged);
    let before = (desk.value(ACTOR), desk.hub().session_list().len());
    let context_before = desk.hub().setting(&key(ACTOR));
    let (status, text) = send(&desk, ACTOR, "one").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(text.contains(ACTOR_REFUSAL), "{text}");
    assert_eq!((desk.value(ACTOR), desk.hub().session_list().len()), before);
    assert_eq!(desk.hub().setting(&key(ACTOR)), context_before);
    assert!(desk.left.try_recv().is_err());
    desk.host.shutdown().await.unwrap();
}
