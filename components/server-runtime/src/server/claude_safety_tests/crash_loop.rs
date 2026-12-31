//! A Controller that crashes again and again (`crash_brake`): after two crashes
//! within ten minutes nothing that waits reaches Claude until it has run for a
//! while. Stops that somebody asked for hold nothing back.
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Extension;
use axum::extract::{Path as Segment, State as Shared};
use axum::http::StatusCode;
use serde_json::json;

use super::hub::{Gate, HubController};
use super::login::MACHINE;
use super::machine::Machine;
use super::{Controller, End};
use crate::core::wait_reason::CRASH_LOOP;
use crate::core::{self, Status};
use crate::managed_calls::Request;
use crate::managed_calls::lifecycle::{Record, State};
use crate::managed_calls::service::{Choice, Ledger};
use crate::model::ResourceWaitKind;
use crate::prompt_origin::RequestCaller;
use crate::server::AuthenticatedProductRequest;
use crate::server::agents::policy::RESUME_RETRY;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::managed_calls::runner;
use crate::server::provider_accounts::controls::{Starts, Uptime};
use crate::server::session_api::{api_session_prompt, new_session_id};
use crate::server::{client_commands, client_ws, session_maintenance};
use crate::store::ProductUserSession;

const SESSIONS: [&str; 5] = ["claude-0", "claude-1", "claude-2", "claude-3", "claude-4"];
/// Longer than the time between two starts of an account, shorter than two.
const ONE_START: Duration = Duration::from_secs(18);
/// Between two starts, less what a busy host may lose.
const APART: Duration = Duration::from_secs(14);
/// Longer than any case here.
pub(super) const LONG: Duration = Duration::from_secs(600);

fn uptime(boot: &str, seconds: u64) -> Uptime {
    Uptime {
        boot: Some(boot.into()),
        ms: seconds * 1_000,
    }
}

/// A process that starts at `now` and has to run for `run` to end a loop.
async fn start(directory: &Path, machine: &Machine, now: Uptime, run: Duration) -> HubController {
    let gate = Gate::recording(Starts::begin_at(directory, &now, run));
    HubController::start_held(directory, machine, None, &gate).await
}

/// Every session has a scheduled message that is overdue at the next start.
async fn with_overdue_drafts(directory: &Path, machine: &Machine) -> HubController {
    let controller = start(directory, machine, uptime("a", 0), LONG).await;
    for session in SESSIONS {
        controller.add_session(session).await;
        controller.store_overdue_draft(session, "later").await;
    }
    controller
}

pub(super) fn shows_the_loop(controller: &HubController, session: &str) -> bool {
    let meta = controller.hub().session_info(session).unwrap().meta;
    meta.resource_wait.as_deref() == Some(CRASH_LOOP)
        && meta.resource_wait_kind == Some(ResourceWaitKind::Transient)
}

async fn until_shown(controller: &HubController, session: &str) {
    // Overdue messages leave one after another.
    for _ in 0..900 {
        if shows_the_loop(controller, session) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{session}: {}", controller.explain().await);
}

/// The message that a person typed is in the queue again, once.
async fn until_kept(controller: &HubController, text: &str) {
    for _ in 0..900 {
        match controller.seen(text, text).0 {
            0 => tokio::time::sleep(Duration::from_millis(100)).await,
            count => return assert_eq!(count, 1, "it is kept once"),
        }
    }
    panic!("{text} is gone: {}", controller.explain().await);
}

/// Without the brake each of these processes starts one more session.
#[tokio::test]
async fn a_loop_of_five_crashes_starts_no_more_than_the_first_one_may() {
    use super::clock::drive;
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let mut controller = with_overdue_drafts(directory, &machine).await;
    for crash in 1..=5 {
        controller.end(End::Crash).await;
        let now = uptime("a", crash * 20);
        controller = start(directory, &machine, now, LONG).await;
        drive(tokio::time::sleep(ONE_START)).await;
        // The first start may still wait for the disk of a busy host.
        let first = drive(machine.wait_for(1)).await;
        assert!(first, "crash {crash}: {}", controller.explain().await);
        let sent = drive(machine.settled()).await.len();
        assert_eq!(sent, 1, "crash {crash}: {}", controller.explain().await);
        assert_eq!(
            machine.after_drive().await.len(),
            1,
            "crash {crash}: late send"
        );
        assert_eq!(machine.launches(), 1, "crash {crash}");
    }

    // The runs of automations wait as well.
    let run = controller.start_run_in_turn("asess_run");
    assert!(drive(tokio::time::timeout(ONE_START, run)).await.is_err());

    // One worker runs. What a person sends there goes out, and a prompt that
    // nobody asked for does not.
    let running = machine.delivered()[0].session.clone();
    machine.finish(&running);
    let asleep = SESSIONS.into_iter().find(|id| *id != running).unwrap();
    until_shown(&controller, asleep).await;
    controller.submit(&running, "typed", "typed").await;
    assert!(
        drive(machine.wait_for(2)).await,
        "{}",
        controller.explain().await
    );
    assert_eq!(machine.delivered()[1].text, "typed");
    machine.finish(&running);
    let id = "__wake__again".to_owned();
    let hub = controller.hub();
    let _ = hub.submit_automatic(&running, "again".into(), id, "schedule");
    until_shown(&controller, &running).await;

    // What another agent sends to that worker passes the wakeup that waits there.
    // A session that sleeps stays asleep.
    say_as(&controller, &agent(), &running, "asked").await;
    say_as(&controller, &agent(), asleep, "asked").await;
    assert!(
        drive(machine.wait_for(3)).await,
        "{}",
        controller.explain().await
    );
    assert_eq!(machine.delivered()[2].text, "asked");
    drive(tokio::time::sleep(ONE_START)).await;
    assert_eq!(drive(machine.settled()).await.len(), 3);
    assert_eq!(machine.after_drive().await.len(), 3, "late automatic send");
    assert_eq!(machine.launches(), 1);
}

fn agent() -> RequestCaller {
    RequestCaller::agent(SESSIONS[0])
}

async fn say_as(controller: &HubController, caller: &RequestCaller, session: &str, text: &str) {
    let hub = controller.hub();
    let resident = hub.ensure_resident(session, "session_prompt").await;
    resident.unwrap();
    let id = format!("{session}-{text}");
    hub.submit(session, text.into(), Vec::new(), Some(id), caller);
}

/// This process crashed twice before, and has nothing to do.
pub(super) async fn looping(directory: &Path, machine: &Machine, run: Duration) -> HubController {
    for second in 0..2 {
        let controller = start(directory, machine, uptime("a", second), LONG).await;
        controller.end(End::Crash).await;
    }
    start(directory, machine, uptime("a", 2), run).await
}

/// `browser`: the credential is the login cookie of a person.
pub(super) fn signed_in(caller: RequestCaller, browser: bool) -> AuthenticatedProductRequest {
    let cookie = ProductUserSession {
        token_hash: "token".into(),
        session_id: "browser".into(),
        user_id: OWNER_ID.into(),
        client_kind: "browser".into(),
        principal_class: "human".into(),
        created_at_ms: 1,
        expires_at_ms: i64::MAX,
        last_seen_at_ms: 1,
        user_agent: None,
        passkey_verified_at_ms: None,
        primary_authenticated_at_ms: 1,
        primary_auth_method: None,
        revoked_at_ms: None,
        revoke_reason: None,
        auth_provider_id: None,
        auth_issuer: None,
        auth_subject: None,
        auth_sid: None,
        id_token_ciphertext: None,
    };
    AuthenticatedProductRequest {
        principal: crate::product_auth::ProductPrincipal {
            user_id: OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller,
        cookie_session: browser.then_some(cookie),
        device_identity: None,
        permissions: None,
    }
}

/// `auth` makes this session. The API begins with its ID; the Machine here cannot
/// prepare a workspace for the rest.
async fn create(controller: &HubController, auth: &AuthenticatedProductRequest, session: &str) {
    let id = new_session_id(controller.state(), auth, Some(session.into()), None);
    controller.add_session(&id).await;
}

/// `auth` sends a prompt with the API.
async fn send(
    controller: &HubController,
    auth: &AuthenticatedProductRequest,
    session: &str,
    text: &str,
) {
    let request = json!({"text": text, "operation": format!("{session}-{text}")});
    let status = api_prompt(controller, auth, session, request).await;
    assert!(status.is_success(), "{session}: {status}");
}

async fn api_prompt(
    controller: &HubController,
    auth: &AuthenticatedProductRequest,
    session: &str,
    request: serde_json::Value,
) -> StatusCode {
    let sent = api_session_prompt(
        Shared(Arc::clone(controller.state())),
        Extension(auth.clone()),
        Segment(session.to_owned()),
        axum::Json(serde_json::from_value(request).unwrap()),
    );
    sent.await.status()
}

/// The same with the connection of a client.
async fn send_connected(
    controller: &HubController,
    auth: &AuthenticatedProductRequest,
    session: &str,
    text: &str,
) {
    let command = json!({"type": "submit", "session_id": session, "text": text,
        "cmid": format!("{session}-{text}")});
    assert!(connected_command(controller, auth, &command).await);
}

async fn connected_command(
    controller: &HubController,
    auth: &AuthenticatedProductRequest,
    command: &serde_json::Value,
) -> bool {
    let state = controller.state();
    let (command, mut held) = (command.to_string(), HashMap::new());
    let (principal, caller) = (&auth.principal, &auth.caller);
    let done = client_ws::handle_command(state, principal, caller, &command, &mut held, None);
    core::signed_in(auth.is_signed_in_person(), done).await
}

/// The worker of `session` ends, and the Controller knows it.
async fn worker_ends(controller: &HubController, machine: &Machine, session: &str) {
    machine.end_agent(session);
    let gone = async {
        while controller.state().supervisor.has_live_worker(session) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(LONG, gone).await.unwrap();
}

/// A new session has not started yet, so whoever makes it starts one more
/// worker. Without certainty that a person did, and that a person sent the
/// prompt, it waits like the others.
#[tokio::test]
async fn only_a_session_that_a_person_opens_by_hand_starts_during_a_loop() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = looping(directory.path(), &machine, LONG).await;
    let person = signed_in(RequestCaller::Person, true);
    // As the command line has it, or any program of that person.
    let device = signed_in(RequestCaller::Person, false);
    let makers = [
        ("by-agent", &signed_in(agent(), true)),
        ("by-automation", &signed_in(RequestCaller::Automation, true)),
        ("by-somebody", &device),
    ];
    for (session, maker) in makers {
        create(&controller, maker, session).await;
        // Whoever sends the prompt.
        send(&controller, &person, session, "go").await;
        until_shown(&controller, session).await;
    }
    for session in ["mine", "taken", "by-program", "typed", "empty"] {
        create(&controller, &person, session).await;
    }
    say_as(&controller, &agent(), "taken", "go").await;
    send(&controller, &device, "by-program", "go").await;
    for session in ["taken", "by-program"] {
        until_shown(&controller, session).await;
    }
    // As for a new session without a prompt, also one of the system.
    let supervisor = &controller.state().supervisor;
    supervisor.start_registered_session("empty").unwrap();
    tokio::time::sleep(ONE_START).await;
    assert!(machine.settled().await.is_empty() && machine.launches() == 0);

    send(&controller, &person, "mine", "go").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    machine.finish("mine");
    say_as(&controller, &agent(), "mine", "more").await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    machine.finish("mine");
    worker_ends(&controller, &machine, "mine").await;

    send_connected(&controller, &person, "typed", "go").await;
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    machine.finish("typed");
    // At once: nothing looks at the workers in between.
    worker_ends(&controller, &machine, "typed").await;

    // Each has started once and is not new any more.
    for session in ["mine", "typed"] {
        send(&controller, &person, session, "again").await;
        until_shown(&controller, session).await;
    }
    tokio::time::sleep(ONE_START).await;
    assert_eq!(machine.settled().await.len(), 3);
    assert_eq!(machine.launches(), 2);
}

/// What a person sends counts only with the row that it makes. Under the same ID a
/// device has one queued already, or queues one after the person was refused.
#[tokio::test]
async fn a_refused_or_repeated_prompt_of_a_person_starts_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = looping(directory.path(), &machine, LONG).await;
    let person = signed_in(RequestCaller::Person, true);
    let device = signed_in(RequestCaller::Person, false);
    let (connected, api) = (["ws-again", "ws-refused"], ["api-again", "api-refused"]);
    for session in connected.into_iter().chain(api) {
        create(&controller, &person, session).await;
    }
    for session in ["ws-again", "api-again"] {
        send(&controller, &device, session, "go").await;
        until_shown(&controller, session).await;
    }
    send_connected(&controller, &person, "ws-again", "go").await;
    send(&controller, &person, "api-again", "go").await;

    controller.trash("ws-refused", true).await;
    let id = "ws-refused-go";
    let command = json!({"type": "submit", "session_id": "ws-refused", "text": "go", "cmid": id});
    assert!(!connected_command(&controller, &person, &command).await);
    controller.trash("ws-refused", false).await;
    let empty = json!({"text": "", "operation": "api-refused-go"});
    let refused = api_prompt(&controller, &person, "api-refused", empty).await;
    assert_eq!(refused, StatusCode::BAD_REQUEST);
    for session in ["ws-refused", "api-refused"] {
        send(&controller, &device, session, "go").await;
        until_shown(&controller, session).await;
    }
    // Longer than a waiting prompt waits before it is tried again.
    tokio::time::sleep(ONE_START).await;
    assert_eq!(machine.launches(), 0, "{}", controller.explain().await);
    assert!(machine.settled().await.is_empty());

    // A row of the person still starts each of them, once it is the first.
    for session in ["ws-refused", "api-refused"] {
        controller.cancel(session, &format!("{session}-go")).await;
    }
    send_connected(&controller, &person, "ws-refused", "mine").await;
    send(&controller, &person, "api-refused", "mine").await;
    let started = async {
        while machine.launches() < 2 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let started = tokio::time::timeout(Duration::from_secs(60), started).await;
    assert!(started.is_ok(), "{}", controller.explain().await);
}

/// A new worker in place of one that runs is a start too. The old one goes on
/// where the Controller can refuse, and is replaced once afterwards where not.
#[tokio::test]
async fn a_running_worker_is_not_replaced_during_a_loop() {
    let run = Duration::from_secs(40);
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let controller = start(directory, &machine, uptime("a", 0), LONG).await;
    controller.add_session("kept").await;
    controller.submit("kept", "first", "first").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    machine.finish("kept");
    machine.settled().await;
    controller.end(End::Crash).await;
    let controller = start(directory, &machine, uptime("a", 1), LONG).await;
    controller.end(End::Crash).await;

    let from = Instant::now();
    let controller = start(directory, &machine, uptime("a", 2), run).await;
    let state = controller.state();
    let connected = async {
        while !state.supervisor.has_live_worker("kept") {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(LONG, connected).await.unwrap();
    let refused = session_maintenance::reload_lease(state, "kept").err();
    assert!(refused.is_some_and(|reason| reason.contains(CRASH_LOOP)));
    let refused = client_commands::reset_session_command(state, "kept".into());
    assert!(matches!(refused, ControlFlow::Continue(Err(reason)) if reason == CRASH_LOOP));

    state.supervisor.recycle_session("kept").unwrap();
    controller.submit("kept", "second", "second").await;
    tokio::time::sleep((from + run).saturating_duration_since(Instant::now())).await;
    assert_eq!((machine.launches(), machine.delivered().len()), (1, 1));

    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    assert_eq!((machine.launches(), machine.settled().await.len()), (2, 2));
}

/// The crashes are too old to count when somebody restarts the Controller, but
/// no process has run for long since.
#[tokio::test]
async fn a_planned_restart_does_not_end_a_loop_early() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let controller = with_overdue_drafts(directory, &machine).await;
    controller.end(End::Crash).await;
    let controller = start(directory, &machine, uptime("a", 1), LONG).await;
    controller.end(End::Crash).await;
    let controller = start(directory, &machine, uptime("a", 590), LONG).await;
    controller.end(End::Release).await;

    let controller = start(directory, &machine, uptime("a", 602), LONG).await;
    tokio::time::sleep(ONE_START).await;
    assert!(machine.settled().await.is_empty() && machine.launches() == 0);
    for session in SESSIONS {
        until_shown(&controller, session).await;
    }
}

/// A session that an agent makes during the loop waits like the older ones, also
/// over a restart, and until its turn.
#[tokio::test]
async fn a_new_session_that_waits_leaves_once_or_is_cancelled() {
    use super::clock::drive;
    let run = Duration::from_secs(40);
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let controller = looping(directory, &machine, LONG).await;
    for session in ["kept", "other", "cancelled"] {
        controller.add_session(session).await;
        say_as(&controller, &agent(), session, "go").await;
        until_shown(&controller, session).await;
    }
    controller.cancel("cancelled", "cancelled-go").await;
    controller.end(End::Release).await;

    let from = tokio::time::Instant::now();
    let controller = start(directory, &machine, uptime("a", 3), run).await;
    for session in ["late", "later"] {
        controller.add_session(session).await;
        say_as(&controller, &agent(), session, "go").await;
    }
    for session in ["kept", "other", "late", "later"] {
        until_shown(&controller, session).await;
    }
    drive(tokio::time::sleep_until(from + run)).await;
    assert!(
        machine.after_drive().await.is_empty(),
        "sent before the start gap"
    );
    assert!(machine.delivered().is_empty() && machine.launches() == 0);
    // Four starts take longer than one wait allows.
    let all = drive(machine.wait_for(3)).await && drive(machine.wait_for(4)).await;
    assert!(all, "{}", controller.explain().await);
    let starts = machine.asked_to_start();
    assert!(
        starts[0].1.duration_since(from.into_std()) >= run + APART,
        "{starts:?}"
    );
    for two in starts.windows(2) {
        assert!(two[1].1 - two[0].1 >= APART, "{starts:?}");
    }
    drive(tokio::time::sleep(ONE_START)).await;
    let sent = drive(machine.settled()).await;
    assert_eq!(machine.after_drive().await, sent, "late or cancelled send");
    let mut sent: Vec<_> = sent.into_iter().map(|sent| sent.session).collect();
    sent.sort();
    assert_eq!(sent, ["kept", "late", "later", "other"]);
}

/// A call starts its child before it has a prompt for it.
#[tokio::test]
async fn a_call_waits_with_the_worker_of_its_child() {
    let run = Duration::from_secs(40);
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = looping(directory.path(), &machine, run).await;
    let from = Instant::now();
    controller.add_session("child").await;
    let state = controller.state();
    let meta = controller.hub().session_info("child").unwrap().meta;
    let record: Record = serde_json::from_value(json!({
        "schema": 1, "call_id": "call", "request_id": "request", "request_digest": "digest",
        "provider": "claude-code", "purpose": "analysis", "access": "read-only", "labels": {},
        "provider_version": meta.provider_version,
        "provider_generation_digest": meta.provider_generation_digest,
        "placement": {"service_id": "s", "parent_session_id": "parent", "parent_revision": "r",
            "machine_id": MACHINE, "workspace_id": "w", "cwd": "/workspace"},
        "child_session_id": "child", "state": "starting", "revision": 2,
        "created_at_ms": 1, "updated_at_ms": 1
    }))
    .unwrap();
    let launch = || runner::start_child(state, &record);
    // It asks again, instead of giving the call up.
    assert_eq!(launch().await, Err(RESUME_RETRY));
    assert!(shows_the_loop(&controller, "child"));
    tokio::time::sleep(ONE_START).await;
    assert_eq!(launch().await, Err(RESUME_RETRY));
    assert_eq!(machine.launches(), 0);
    // It is much older, but only what it does not wait for counts.
    let waits = 5_000;
    assert!(runner::launch_age(state, &record) < waits);
    let released = from + run + Duration::from_secs(10);
    tokio::time::sleep(released.saturating_duration_since(Instant::now())).await;
    assert_eq!(launch().await, Err(RESUME_RETRY), "it waits for its turn");
    assert!(!shows_the_loop(&controller, "child"));
    assert!(runner::launch_age(state, &record) < waits);

    let started = async {
        while machine.launches() == 0 {
            let _ = tokio::time::timeout(Duration::from_secs(5), launch()).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    let started = tokio::time::timeout(Duration::from_secs(90), started).await;
    assert!(started.is_ok(), "{}", controller.explain().await);
    assert_eq!(machine.launches(), 1);
    controller.end(End::Release).await;

    // Without a loop its age counts.
    let controller = start(directory.path(), &machine, uptime("b", 1), run).await;
    assert!(runner::launch_age(controller.state(), &record) > 1_000_000);
}

/// Everything leaves once when the process has run long enough, in turn.
#[tokio::test]
async fn what_waited_during_a_loop_leaves_once_and_in_turn_afterwards() {
    let run = Duration::from_secs(40);
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let controller = start(directory, &machine, uptime("a", 0), LONG).await;
    for session in ["typed", "timed", "older"] {
        controller.add_session(session).await;
    }
    controller.store_overdue_draft("timed", "later").await;
    controller.store_overdue_draft("older", "later").await;
    controller.end(End::Crash).await;
    let controller = start(directory, &machine, uptime("a", 1), LONG).await;
    controller.end(End::Crash).await;

    let from = Instant::now();
    let controller = start(directory, &machine, uptime("a", 2), run).await;
    controller.submit("typed", "typed", "typed").await;
    for session in ["typed", "timed", "older"] {
        until_shown(&controller, session).await;
    }
    // The wait shows before the prompt is back in the queue.
    until_kept(&controller, "typed").await;
    let left = (from + run).saturating_duration_since(Instant::now());
    tokio::time::sleep(left).await;
    assert!(machine.delivered().is_empty() && machine.launches() == 0);

    // Each may leave later than its turn when the disk of a busy host is slow, and
    // the next one with it. It must not leave earlier.
    let all = machine.wait_within(3, Duration::from_secs(300)).await;
    assert!(all, "{}", controller.explain().await);
    let starts = machine.asked_to_start();
    let first = starts[0].1.duration_since(from);
    assert!(first >= run + APART, "{first:?}");
    for two in starts.windows(2) {
        assert!(two[1].1 - two[0].1 >= APART, "{starts:?}");
    }
    tokio::time::sleep(ONE_START).await;
    let mut sent: Vec<_> = (machine.settled().await.into_iter())
        .map(|sent| sent.session)
        .collect();
    sent.sort();
    assert_eq!(sent, ["older", "timed", "typed"]);
    assert!(!shows_the_loop(&controller, "typed"));
}

/// Releases, restarts by the operator and orderly reboots: each process goes on
/// with the next session, as before.
#[tokio::test]
async fn planned_restarts_hold_nothing_back() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let mut controller = with_overdue_drafts(directory, &machine).await;
    let restarts = [(End::Release, "a"), (End::Cut, "a"), (End::Release, "b")];
    for (sent, (how, boot)) in (1..).zip(restarts) {
        controller.end(how).await;
        controller = start(directory, &machine, uptime(boot, sent), LONG).await;
        assert!(
            machine.wait_for(usize::try_from(sent).unwrap()).await,
            "{how:?}: {}",
            controller.explain().await
        );
        assert!(!SESSIONS.iter().any(|id| shows_the_loop(&controller, id)));
    }
}

/// The time of day goes back by a year between two processes: the sessions seem
/// to be made later than the process that has to hold them.
#[tokio::test]
async fn a_clock_that_goes_back_does_not_release_the_brake() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let controller = with_overdue_drafts(directory, &machine).await;
    controller.end(End::Crash).await;
    let controller = start(directory, &machine, uptime("a", 1), LONG).await;
    let later = "UPDATE sessions SET created_at_ms = created_at_ms + 31536000000";
    controller.store().execute_for_test(later).await.unwrap();
    controller.end(End::Crash).await;

    let controller = start(directory, &machine, uptime("a", 2), LONG).await;
    let meta = controller.hub().session_info(SESSIONS[0]).unwrap().meta;
    let now = chrono::Utc::now().timestamp_millis();
    assert!(meta.created_at_ms.unwrap() > now, "made in the future");
    tokio::time::sleep(ONE_START).await;
    assert!(machine.settled().await.is_empty());
    for session in SESSIONS {
        until_shown(&controller, session).await;
    }
}

/// The child of a call that was cancelled meanwhile never starts, and does not go
/// on as one that waits.
#[tokio::test]
async fn a_call_that_waits_can_be_cancelled() {
    let run = Duration::from_secs(40);
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = looping(directory.path(), &machine, run).await;
    controller.add_session("parent").await;
    controller.add_session("child").await;
    let (hub, state) = (controller.hub(), controller.state());
    let mut parent = hub.session_info("parent").unwrap().meta;
    parent.workspace_id = Some("project".into());
    let child = hub.session_info("child").unwrap().meta;
    let ledger = Ledger::for_parent(controller.store(), &state.service_id, &parent).unwrap();
    let request = json!({"schema": 1, "request_id": "request", "purpose": "analysis",
        "instruction": "check", "context": {"scope": "current-worktree"},
        "access": "read-only", "conversation": {"mode": "fresh"}});
    let request = Request::parse(request.to_string().as_bytes()).unwrap();
    let call = ledger
        .admit(
            "claude-code",
            &request,
            "call",
            "child",
            &Choice::explicit(),
        )
        .await
        .unwrap();
    let (version, digest) = (&child.provider_version, &child.provider_generation_digest);
    let claimed = ledger.claim(&call.call_id, MACHINE, version, digest).await;
    let (record, _) = claimed.unwrap().unwrap();
    hub.set_status("child", Status::Starting, None);

    runner::starting_step(state, &record).await;
    assert!(shows_the_loop(&controller, "child"));
    let mut cancelled = record.clone();
    cancelled.revision += 1;
    cancelled.cancel_requested_at_ms = Some(record.updated_at_ms);
    assert!(ledger.advance(&record, &cancelled).await.unwrap());
    runner::starting_step(state, &cancelled).await;
    let child = hub.session_info("child").unwrap().meta;
    assert_eq!((child.status, child.resource_wait), (Status::Exited, None));
    let store = controller.store();
    let stored = store.managed_call("parent", &record.call_id).await.unwrap();
    assert_eq!(stored.unwrap().state, State::Stopping);
    tokio::time::sleep(run + ONE_START).await;
    assert_eq!(machine.launches(), 0);
}
