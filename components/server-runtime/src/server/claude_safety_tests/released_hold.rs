//! A message that was to end a turn holds the queue while nobody knows whether it
//! arrived. Only a person lets the queue go on.
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Extension, Json, Path, State};
use axum::http::StatusCode;
use serde_json::{Value, json};

use super::hub::HubController;
use super::machine::Machine;
use super::{Controller as _, End};
use crate::agent_model::Status;
use crate::core::settings_keys::SESSION_DELIVERY_HOLD_PREFIX;
use crate::prompt_origin::RequestCaller;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::{AuthenticatedProductRequest, send_delivery};

pub(super) fn signed_in_as(caller: RequestCaller) -> AuthenticatedProductRequest {
    AuthenticatedProductRequest {
        principal: crate::product_auth::ProductPrincipal {
            user_id: OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    }
}

/// Ask as the endpoint is asked. Answers the status and what it says.
pub(super) async fn release(
    controller: &HubController,
    session: &str,
    operation: &str,
    caller: RequestCaller,
) -> (StatusCode, String) {
    let caller = signed_in_as(caller);
    let request = serde_json::from_value(json!({"operation": operation})).unwrap();
    let state = State(Arc::clone(controller.state()));
    let path = Path(session.to_owned());
    let asked = send_delivery::release(state, Extension(caller), path, Json(request));
    let asked = tokio::time::timeout(Duration::from_secs(10), asked).await;
    let answer = asked.expect("a refusal waits for nobody");
    let status = answer.status();
    let body = axum::body::to_bytes(answer.into_body(), 4_096).await;
    (status, String::from_utf8(body.unwrap().to_vec()).unwrap())
}

/// Neither an agent, for itself or for another session, nor an automation.
pub(super) async fn nobody_else_releases(
    controller: &HubController,
    machine: &Machine,
    (session, operation): (&str, &str),
    case: &str,
) {
    let before = machine.settled().await.len();
    for caller in [
        RequestCaller::agent(session),
        RequestCaller::agent("other"),
        RequestCaller::Automation,
    ] {
        let case = format!("{case}, {caller:?}");
        let (status, says) = release(controller, session, operation, caller).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{case}");
        assert!(says.contains("A person must decide"), "{case}: {says}");
        let hold = controller.hub().delivery_hold(session);
        assert_eq!(hold.as_deref(), Some(operation), "{case}");
        let sent = machine.settled().await.len();
        assert_eq!(sent, before, "{case}: the queue went on");
    }
}

/// Its worker has no turn and could take the next prompt.
pub(super) async fn idle(controller: &HubController, session: &str) {
    let state = controller.state();
    let idle = async {
        while state.hub.status(session) != Some(Status::Running)
            || state.supervisor.delivery_target(session).is_some()
            || state.supervisor.delivery_controls(session).version == 0
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let idle = tokio::time::timeout(Duration::from_secs(60), idle).await;
    assert!(idle.is_ok(), "{}", controller.explain().await);
}

/// What the store has of a message whose sender is gone: its receipt and its hold.
pub(super) async fn left_behind(controller: &HubController, session: &str, receipt: Option<Value>) {
    let store = controller.store();
    let operation = format!("send:{OPERATION}");
    let admitted = store.admit_agent_operation(OWNER_ID, session, &operation, "hash");
    admitted.await.unwrap();
    if let Some(receipt) = receipt {
        let over = store.finish_agent_operation(OWNER_ID, session, &operation, &receipt);
        over.await.unwrap();
    }
}

pub(super) const OPERATION: &str = "stop";

async fn hold_in_the_hub(controller: &HubController, session: &str) {
    let key = format!("{SESSION_DELIVERY_HOLD_PREFIX}{session}");
    let stored = controller.store();
    stored.put_setting(&key, &json!(OPERATION)).await.unwrap();
    (controller.hub()).publish_delivery_hold(session, Some(OPERATION.into()));
}

/// Every way to end without a result, by what its receipt says. The last one
/// stopped before it could say anything.
const ENDS: [(&str, Option<&str>); 5] = [
    (
        "claude-0",
        Some("Cancellation acknowledgement is unknown; queue held."),
    ),
    ("claude-1", Some("Turn settlement is unknown; queue held.")),
    (
        "claude-2",
        Some("Provider maintenance began after cancellation; queue held."),
    ),
    (
        "claude-3",
        Some("Replacement admission is unresolved; queue held."),
    ),
    ("claude-4", None),
];

#[tokio::test]
async fn only_a_person_lets_the_queue_go_on_after_an_unclear_interruption() {
    use super::clock::drive;
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    for (n, (session, error)) in ENDS.into_iter().enumerate() {
        controller.add_session(session).await;
        controller.submit(session, "first", "first").await;
        assert!(drive(machine.wait_for(n + 1)).await, "{session}");
        machine.echo(session, "first", "first");
        machine.finish(session);
        idle(&controller, session).await;
        let receipt = error.map(|error| json!({"status": "unknown", "error": error}));
        left_behind(&controller, session, receipt).await;
        hold_in_the_hub(&controller, session).await;
        controller.submit(session, "next", "next").await;
    }
    // Each session keeps its own sequence of refusals and full quiet periods.
    // Only the person below may change the shared delivery count.
    let check = async |controller: &HubController, prefix: &str| {
        let machine = &machine;
        let checks = ENDS.map(|(session, error)| async move {
            let held = (session, OPERATION);
            let case = format!("{prefix}{error:?}");
            nobody_else_releases(controller, machine, held, &case).await;
        });
        futures::future::join_all(checks).await;
    };
    drive(check(&controller, "")).await;
    assert_eq!(
        machine.after_drive().await.len(),
        ENDS.len(),
        "sent while held"
    );
    let stored = controller.hub().store_barrier().unwrap().await;
    assert!(stored.unwrap().unwrap());
    controller.end(End::Crash).await;

    // The hold came back from the store, and the rule is the same.
    let controller = HubController::start(directory.path(), &machine).await;
    for (session, _) in ENDS {
        idle(&controller, session).await;
    }
    drive(check(&controller, "restarted, ")).await;
    assert_eq!(
        machine.after_drive().await.len(),
        ENDS.len(),
        "sent on restart"
    );
    for (n, (session, error)) in ENDS.into_iter().enumerate() {
        let sent = ENDS.len() + n;
        assert_eq!(drive(machine.settled()).await.len(), sent, "{error:?}");
        let (status, says) = release(&controller, session, OPERATION, RequestCaller::Person).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{error:?}: {says}");
        assert!(drive(machine.wait_for(sent + 1)).await, "{error:?}");
        let last = drive(machine.settled()).await.pop().unwrap();
        assert_eq!((last.session.as_str(), last.id.as_str()), (session, "next"));
    }
    assert_eq!(
        machine.after_drive().await.len(),
        2 * ENDS.len(),
        "sent twice"
    );
    controller.end(End::Release).await;
}

/// The turn is over, and the message is about to take the next one. It gives the
/// hold back itself, so nothing goes ahead of it.
#[tokio::test]
async fn a_message_still_at_work_keeps_its_hold_and_goes_first() {
    const SESSION: &str = "claude-0";
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    machine.confirm_cancels();
    let controller = HubController::start(directory.path(), &machine).await;
    let state = controller.state();
    controller.add_session(SESSION).await;
    controller.submit(SESSION, "first", "first").await;
    let running = async {
        loop {
            match state.supervisor.delivery_target(SESSION) {
                Some(target) if machine.running() == 1 => return target,
                _ => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    };
    let running = tokio::time::timeout(Duration::from_secs(60), running);
    let target = running.await.expect("a turn runs");
    controller.submit(SESSION, "next", "next").await;
    let request = serde_json::from_value(json!({
        "text": "instead", "delivery": "interrupt", "operation": OPERATION, "target": target,
    }));
    let (sender, request) = (RequestCaller::Person, request.unwrap());
    // It goes on by itself after this answer.
    send_delivery::submit(Arc::clone(state), SESSION.into(), sender, request).await;
    let cancelled = async {
        while machine.cancelled() == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let cancelled = tokio::time::timeout(Duration::from_secs(60), cancelled);
    cancelled.await.expect("the turn is cancelled");
    let stalled = send_delivery::stall_holds().await;
    machine.echo(SESSION, "first", "first");
    machine.finish(SESSION);
    idle(&controller, SESSION).await;
    nobody_else_releases(&controller, &machine, (SESSION, OPERATION), "at work").await;
    drop(stalled);

    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    assert_eq!(machine.settled().await[1].id, OPERATION);
    machine.echo(SESSION, OPERATION, "instead");
    machine.finish(SESSION);
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    let sent = machine.settled().await;
    assert_eq!((sent.len(), sent[2].id.as_str()), (3, "next"));
    assert_eq!(controller.hub().delivery_hold(SESSION), None);
    controller.end(End::Release).await;
}
