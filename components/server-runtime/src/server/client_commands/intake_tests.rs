//! An alert that comes again reaches the session that works on it. When an actor
//! has that session, the prompt goes there, and a repeat of the request is no
//! second prompt, whatever became of the first answer.
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt as _;

use super::*;
use crate::core::TriggerSessionMeta;
use crate::server::external_intake::{Config, Service, routes};

const TOKEN: &str = "a-token-of-the-tests-that-is-long-enough";

/// As after a start: the Controller remembers no request.
fn intake(desk: &Desk) -> Router {
    let config = Config {
        token_sha256: Some(sha2::Sha256::digest(TOKEN).into()),
        verdict_socket: None,
        provider: "codex".into(),
        machine: "test-native".into(),
        workspace: "/tmp".into(),
        public_url: None,
        timeout: Duration::from_secs(60),
    };
    routes(Service::new(Arc::clone(&desk.fixture.state), config))
}

/// One alert for each session. `key` names the request.
async fn alert(intake: &Router, session: &str, key: &str) -> (StatusCode, Value) {
    let body = json!({
        "kind": "alert_triage", "episode_id": key, "episode_key": session,
        "source": "probe", "title": "A disk is full", "body": key,
    });
    let request = Request::post("/api/v1/intake/dispatch")
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()));
    let answer = intake.clone().oneshot(request.unwrap()).await.unwrap();
    let status = answer.status();
    let body = axum::body::to_bytes(answer.into_body(), 1 << 16).await;
    (status, serde_json::from_slice(&body.unwrap()).unwrap())
}

async fn desk(provider: &str) -> Desk {
    let mut desk = Desk::new(provider).await;
    for session in [HUB, ACTOR] {
        let trigger = TriggerSessionMeta {
            kind: "alert_triage".into(),
            source: "probe".into(),
            correlation_key: Some(session.into()),
            outcome: "running".into(),
            settled_at_ms: None,
            auto_trash_at_ms: None,
        };
        desk.hub().set_session_trigger(session, Some(trigger));
        let pause = json!({"type": "set_paused", "paused": true});
        assert!(desk.ask(session, &pause).await);
    }
    desk
}

/// The rows of a session, without the IDs of the request.
fn rows(desk: &Desk, session: &str) -> Vec<Value> {
    let mut rows = desk.seen(session)["queue"].as_array().unwrap().clone();
    for row in &mut rows {
        let cmid = row["cmid"].take();
        assert!(cmid.as_str().unwrap().starts_with("intake:intk"), "{cmid}");
    }
    rows
}

#[tokio::test]
async fn an_alert_that_comes_again_goes_to_the_actor_of_its_session() {
    for provider in ["codex", "claude-code"] {
        let desk = desk(provider).await;
        let intake = intake(&desk);
        for session in [HUB, ACTOR] {
            for key in ["one", "two"] {
                let key = format!("{key} of {session}");
                let (status, body) = alert(&intake, session, &key).await;
                assert_eq!(status, StatusCode::ACCEPTED, "{body}");
                assert_eq!(body["dispatch"]["session_id"], session);
                // The Controller still knows this one.
                let (status, again) = alert(&intake, session, &key).await;
                assert_eq!(
                    (status, &again["deduplicated"]),
                    (StatusCode::OK, &json!(true))
                );
                assert_eq!(again["dispatch"], body["dispatch"]);
            }
        }
        let plain = |session: &str| {
            let rows = rows(&desk, session).into_iter();
            let rows = rows.map(|row| row.to_string().replace(session, "session"));
            rows.collect::<Vec<_>>()
        };
        assert_eq!(plain(ACTOR).len(), 2);
        assert_eq!(plain(ACTOR), plain(HUB));
        desk.host.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn an_alert_whose_answer_was_lost_is_one_prompt() {
    let mut desk = desk("claude-code").await;
    // Certainly not stored, so the caller hears that.
    desk.fail(&[Fault::Before, Fault::Before]);
    let (status, body) = alert(&intake(&desk), ACTOR, "one").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], NOT_STORED);
    assert_eq!(rows(&desk, ACTOR), [json!(null); 0]);
    // It is stored, but nobody can say so.
    desk.fail(&[Fault::After, Fault::After, Fault::Gone]);
    let (status, body) = alert(&intake(&desk), ACTOR, "one").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    desk.commands.faults.lock().clear();
    // The caller asks again, also a Controller that has started since.
    let mut ids = Vec::new();
    for _ in 0..2 {
        let (status, body) = alert(&intake(&desk), ACTOR, "one").await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        ids.push(body["dispatch"]["dispatch_id"].clone());
    }
    assert_eq!(ids[0], ids[1]);
    assert_eq!(rows(&desk, ACTOR).len(), 1);
    // Also after it was sent.
    let go = json!({"type": "set_paused", "paused": false});
    assert!(desk.ask(ACTOR, &go).await);
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
    let (status, _) = alert(&intake(&desk), ACTOR, "one").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    desk.drain().await;
    assert_eq!(rows(&desk, ACTOR).len(), 0);
    assert_eq!(desk.scalar("SELECT count(*) FROM effects"), 1);
    assert!(desk.left.try_recv().is_err(), "the Hub sent it instead");
    desk.host.shutdown().await.unwrap();
}
