//! A Controller that crashes again and again (`crash_brake`): after two crashes
//! within ten minutes nothing that waits reaches Claude until it has run for a
//! while. Stops that somebody asked for hold nothing back.
use std::path::Path;
use std::time::Duration;

use serde_json::json;

use super::hub::{Gate, HubController};
use super::login::MACHINE;
use super::machine::Machine;
use super::{Controller, End};
use crate::core::Status;
use crate::core::wait_reason::CRASH_LOOP;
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
use crate::server::session_api::new_session_id;
use crate::store::ProductUserSession;

const SESSIONS: [&str; 5] = ["claude-0", "claude-1", "claude-2", "claude-3", "claude-4"];
/// Longer than the time between two starts of an account, shorter than two.
const ONE_START: Duration = Duration::from_secs(18);
/// Between two starts, less what a busy host may lose.
const APART: Duration = Duration::from_secs(14);
/// Longer than any case here.
const LONG: Duration = Duration::from_secs(600);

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

/// Every session has a wakeup that is overdue at the next start.
async fn with_overdue_wakeups(directory: &Path, machine: &Machine) -> HubController {
    let controller = start(directory, machine, uptime("a", 0), LONG).await;
    for session in SESSIONS {
        controller.add_session(session).await;
        controller.store_overdue_wakeup(session, "wakeup").await;
    }
    controller
}

fn shows_the_loop(controller: &HubController, session: &str) -> bool {
    let meta = controller.hub().session_info(session).unwrap().meta;
    meta.resource_wait.as_deref() == Some(CRASH_LOOP)
        && meta.resource_wait_kind == Some(ResourceWaitKind::Transient)
}

async fn until_shown(controller: &HubController, session: &str) {
    // Overdue wakeups fire one after another.
    for _ in 0..900 {
        if shows_the_loop(controller, session) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{session}: {}", controller.explain().await);
}

/// Without the brake each of these processes starts one more session.
#[tokio::test]
async fn a_loop_of_five_crashes_starts_no_more_than_the_first_one_may() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let mut controller = with_overdue_wakeups(directory, &machine).await;
    for crash in 1..=5 {
        controller.end(End::Crash).await;
        let now = uptime("a", crash * 20);
        controller = start(directory, &machine, now, LONG).await;
        tokio::time::sleep(ONE_START).await;
        let sent = machine.settled().await.len();
        assert_eq!(sent, 1, "crash {crash}: {}", controller.explain().await);
        assert_eq!(machine.launches(), 1, "crash {crash}");
    }

    // The runs of automations wait as well.
    let run = controller.start_run_in_turn("asess_run");
    assert!(tokio::time::timeout(ONE_START, run).await.is_err());

    // One worker runs. What a person sends there goes out, and a prompt that
    // nobody asked for does not.
    let running = machine.delivered()[0].session.clone();
    machine.finish(&running);
    let asleep = SESSIONS.into_iter().find(|id| *id != running).unwrap();
    until_shown(&controller, asleep).await;
    controller.submit(&running, "typed", "typed").await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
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
    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
    assert_eq!(machine.delivered()[2].text, "asked");
    tokio::time::sleep(ONE_START).await;
    assert_eq!(machine.settled().await.len(), 3);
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
async fn looping(directory: &Path, machine: &Machine, run: Duration) -> HubController {
    for second in 0..2 {
        let controller = start(directory, machine, uptime("a", second), LONG).await;
        controller.end(End::Crash).await;
    }
    start(directory, machine, uptime("a", 2), run).await
}

/// `browser`: the credential is the login cookie of a person.
fn signed_in(caller: RequestCaller, browser: bool) -> AuthenticatedProductRequest {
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
async fn create(controller: &HubController, auth: AuthenticatedProductRequest, session: &str) {
    let id = new_session_id(controller.state(), &auth, Some(session.into()), false);
    controller.add_session(&id).await;
}

/// A new session has not started yet, so whoever makes it starts one more
/// worker. Without certainty that a person did, it waits like the others.
#[tokio::test]
async fn only_a_session_that_a_person_opens_by_hand_starts_during_a_loop() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = looping(directory.path(), &machine, LONG).await;
    let person = RequestCaller::Person;
    let makers = [
        ("by-agent", agent(), true),
        ("by-automation", RequestCaller::Automation, true),
        ("by-somebody", person.clone(), false),
    ];
    for (session, maker, browser) in makers {
        create(&controller, signed_in(maker, browser), session).await;
        // Whoever sends the prompt.
        say_as(&controller, &person, session, "go").await;
        until_shown(&controller, session).await;
    }
    for session in ["mine", "taken"] {
        create(&controller, signed_in(person.clone(), true), session).await;
    }
    say_as(&controller, &agent(), "taken", "go").await;
    until_shown(&controller, "taken").await;
    tokio::time::sleep(ONE_START).await;
    assert!(machine.settled().await.is_empty() && machine.launches() == 0);

    say_as(&controller, &person, "mine", "go").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    machine.finish("mine");
    say_as(&controller, &agent(), "mine", "more").await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    machine.finish("mine");

    // It is not new any more.
    tokio::time::sleep(Duration::from_secs(5)).await;
    machine.end_agent("mine");
    let gone = async {
        while controller.state().supervisor.has_live_worker("mine") {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(LONG, gone).await.unwrap();
    say_as(&controller, &person, "mine", "again").await;
    until_shown(&controller, "mine").await;
    tokio::time::sleep(ONE_START).await;
    assert_eq!(machine.settled().await.len(), 2);
    assert_eq!(machine.launches(), 1);
}

/// A session that an agent makes during the loop waits like the older ones, also
/// over a restart, and until its turn.
#[tokio::test]
async fn a_new_session_that_waits_leaves_once_or_is_cancelled() {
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

    let from = std::time::Instant::now();
    let controller = start(directory, &machine, uptime("a", 3), run).await;
    for session in ["late", "later"] {
        controller.add_session(session).await;
        say_as(&controller, &agent(), session, "go").await;
    }
    for session in ["kept", "other", "late", "later"] {
        until_shown(&controller, session).await;
    }
    tokio::time::sleep((from + run).saturating_duration_since(std::time::Instant::now())).await;
    assert!(machine.delivered().is_empty() && machine.launches() == 0);
    // Four starts take longer than one wait allows.
    let all = machine.wait_for(3).await && machine.wait_for(4).await;
    assert!(all, "{}", controller.explain().await);
    let starts = machine.asked_to_start();
    assert!(
        starts[0].1.duration_since(from) >= run + APART,
        "{starts:?}"
    );
    for two in starts.windows(2) {
        assert!(two[1].1 - two[0].1 >= APART, "{starts:?}");
    }
    tokio::time::sleep(ONE_START).await;
    let sent = machine.settled().await;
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
    // It is much older than the time that a launch may take.
    assert!(!runner::launch_expired(state, &record));

    let started = async {
        while machine.launches() == 0 {
            let _ = tokio::time::timeout(Duration::from_secs(5), launch()).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    let started = tokio::time::timeout(Duration::from_secs(90), started).await;
    assert!(started.is_ok(), "{}", controller.explain().await);
    assert_eq!(machine.launches(), 1);
    assert!(!runner::launch_expired(state, &record));
    controller.end(End::Release).await;

    // Without a loop its age counts.
    let controller = start(directory.path(), &machine, uptime("b", 1), run).await;
    assert!(runner::launch_expired(controller.state(), &record));
}

/// Everything leaves once when the process has run long enough, in turn.
#[tokio::test]
async fn what_waited_during_a_loop_leaves_once_and_in_turn_afterwards() {
    let run = Duration::from_secs(40);
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let controller = start(directory, &machine, uptime("a", 0), LONG).await;
    for session in ["typed", "woken", "older"] {
        controller.add_session(session).await;
    }
    controller.store_overdue_wakeup("woken", "wakeup").await;
    controller.store_overdue_wakeup("older", "wakeup").await;
    controller.end(End::Crash).await;
    let controller = start(directory, &machine, uptime("a", 1), LONG).await;
    controller.end(End::Crash).await;

    let from = std::time::Instant::now();
    let controller = start(directory, &machine, uptime("a", 2), run).await;
    controller.submit("typed", "typed", "typed").await;
    for session in ["typed", "woken", "older"] {
        until_shown(&controller, session).await;
    }
    assert_eq!(controller.seen("typed", "typed").0, 1, "it is kept");
    let left = (from + run).saturating_duration_since(std::time::Instant::now());
    tokio::time::sleep(left).await;
    assert!(machine.delivered().is_empty() && machine.launches() == 0);

    assert!(machine.wait_for(3).await, "{}", controller.explain().await);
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
    assert_eq!(sent, ["older", "typed", "woken"]);
    assert!(!shows_the_loop(&controller, "typed"));
}

/// Releases, restarts by the operator and orderly reboots: each process goes on
/// with the next session, as before.
#[tokio::test]
async fn planned_restarts_hold_nothing_back() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path();
    let machine = Machine::default();
    let mut controller = with_overdue_wakeups(directory, &machine).await;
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
    let controller = with_overdue_wakeups(directory, &machine).await;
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
