//! A person creates sessions while the switch is on. Each begins at its actor, once,
//! and its first prompt leaves once or waits as a draft, whatever step a kill hits.
use std::collections::HashMap;

use axum::Extension;
use axum::body::Body;
use axum::extract::{Json, Path as AtPath, State};
use axum::http::{Request, StatusCode};
use axum::routing::post;
use tokio::sync::Semaphore;
use tower::ServiceExt as _;

use super::*;
use crate::machine_protocol::{MACHINE_PROTOCOL_VERSION, MachineCommand, MachineEvent};
use crate::server::agents::tests_support::{
    allow_named_accounts, changed_package, identity, seed, signed_in,
};
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::claude_safety_tests::hub::registration;
use crate::server::claude_safety_tests::login::MACHINE;
use crate::server::session_births::{Successor, successor};
use crate::server::session_context::fork;
use crate::server::{AuthenticatedProductRequest, client_ws, session_api, session_create_replay};

const SOURCE: &str = "/projects/matrix";
const BORN: &str = "born";
const ACTION: &str = "MATRIX_TEST_SESSION_BEGINS_AS";
const FAILS: &str = "MATRIX_TEST_WORKSPACE_FAILS";

/// The Machine has Codex and one project. With `prepares` it makes the workspace.
pub(super) async fn can_create(controller: &HubController, prepares: bool) {
    let at_once = Arc::new(Semaphore::new(Semaphore::MAX_PERMITS));
    can_create_when(controller, prepares, at_once).await;
}

/// The same, but each answer about a workspace waits for `ready`.
pub(super) async fn can_create_when(
    controller: &HubController,
    prepares: bool,
    ready: Arc<Semaphore>,
) {
    let (state, store) = (controller.state(), controller.store());
    allow_named_accounts(state);
    let known = account(controller).await;
    if known.is_none() {
        seed(state, CODEX).await.unwrap();
    }
    let package = changed_package("codex", &[("/authentication/required", json!(false))]);
    let contract = package.contract_fingerprint.clone();
    let auth = package
        .manifest
        .compatibility
        .auth_contract_fingerprint
        .clone();
    let (version, digest) = state.provider_catalog.install_fixture_package(package);
    if known.is_none() {
        let account = account(controller).await.unwrap().parse().unwrap();
        signed_in(&store, (account, MACHINE), (&version, &digest), auth).await;
        identity(state).await.unwrap();
    }
    let inventory = json!({
        "workspaces": [{"id": "matrix", "display_name": "Matrix", "canonical_path": SOURCE}],
        "plugins": [{
            "plugin_id": "codex", "plugin_version": version, "generation_digest": digest,
            "contract_fingerprint": contract, "state": "active",
        }],
    });
    let key = store.machine_public_key(MACHINE).await.unwrap().unwrap();
    let connected = store.machine_connected(
        MACHINE,
        &key,
        "epoch",
        "linux",
        "x86_64",
        "outbound_wss",
        &inventory,
    );
    connected.await.unwrap();
    let (tx, mut commands) = tokio::sync::mpsc::unbounded_channel();
    let version = MACHINE_PROTOCOL_VERSION;
    let connection =
        (state.machine_control).install(MACHINE.into(), "epoch".into(), false, version, tx);
    let state = Arc::clone(state);
    tokio::spawn(async move {
        while let Some(command) = commands.recv().await {
            let MachineCommand::AdapterRequest {
                adapter,
                payload,
                request_id,
                ..
            } = command
            else {
                continue;
            };
            assert_eq!(adapter, "workspace");
            let id = payload["session_id"].as_str().unwrap();
            ready.acquire().await.unwrap().forget();
            let event = MachineEvent::AdapterResponse {
                request_id,
                accepted: prepares,
                payload: prepares.then(|| {
                    json!({
                        "source_path": SOURCE, "path": format!("/tasks/{id}"),
                        "revision": "r1", "isolated": true, "created": true,
                    })
                }),
                detail: (!prepares).then(|| "the disk is full".to_owned()),
                refusal: None,
            };
            state.machine_control.record_remote(&connection, event);
        }
    });
}

pub(super) fn person(controller: &HubController) -> AuthenticatedProductRequest {
    AuthenticatedProductRequest {
        principal: owner(),
        caller: RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: controller.hub().observe_product_permissions("owner"),
    }
}

/// `POST /api/sessions` as a client sends it.
async fn create(controller: &HubController, key: &str, request: Value) -> (StatusCode, Value) {
    let state = Arc::clone(controller.state());
    let replay =
        axum::middleware::from_fn_with_state(Arc::clone(&state), session_create_replay::replay);
    let app = axum::Router::new()
        .route("/api/sessions", post(session_api::api_new_session))
        .layer(replay)
        .layer(Extension(person(controller)))
        .with_state(state);
    let request = Request::post("/api/sessions")
        .header("content-type", "application/json")
        .header("idempotency-key", key)
        .body(Body::from(request.to_string()))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&body).into_owned();
    (status, serde_json::from_slice(&body).unwrap_or(json!(text)))
}

pub(super) async fn account(controller: &HubController) -> Option<String> {
    let registry = controller.store().provider_accounts(OWNER_ID).await;
    let mut accounts = registry.unwrap().accounts.into_iter();
    let account = accounts.find(|account| account.provider_id == CODEX)?;
    Some(account.id.as_str().to_owned())
}

async fn wanted(controller: &HubController) -> Value {
    json!({
        "provider": CODEX, "provider_account_id": account(controller).await.unwrap(), "machine_id": MACHINE,
        "cwd": "matrix", "origin": "web", "initial_prompt": "the first prompt",
    })
}

pub(super) async fn switch(controller: &HubController, dir: &Path, on: bool) {
    let moves = moves(controller, dir);
    let request = serde_json::from_value(json!({"provider": CODEX, "on": on})).unwrap();
    moves.begin_at_actors(&request).await.unwrap();
    let births = moves.births().await.unwrap();
    assert_eq!(
        births["at_actors"],
        if on { json!([CODEX]) } else { json!([]) }
    );
}

/// The IDs of the sessions that `seeded` did not make.
pub(super) fn created(dir: &Path) -> Vec<String> {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let query = "SELECT id FROM sessions WHERE id NOT IN (?1, ?2) ORDER BY id";
    let mut query = db.prepare(query).unwrap();
    let rows = query.query_map([MOVED, OTHER], |row| row.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

/// Mark, open plans, and queue with drafts, as the main Store has them.
fn kept(dir: &Path, id: &str) -> (Option<String>, i64, String) {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let query = "SELECT (SELECT value FROM settings WHERE key='session_ledger:session:' || ?1),
         (SELECT count(*) FROM session_births), queue || drafts FROM sessions WHERE id=?1";
    db.query_row(query, [id], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })
    .unwrap()
}

fn sent(machine: &Machine, id: &str) -> usize {
    let first = format!("initial:{id}");
    let delivered = machine.delivered();
    delivered.iter().filter(|prompt| prompt.id == first).count()
}

#[test]
fn a_new_session_begins_at_its_actor_and_sends_its_first_prompt_once() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    gone(dir);
    let id = process(async {
        let controller = runs(dir, &machine).await;
        can_create(&controller, true).await;
        switch(&controller, dir, true).await;
        let (status, answer) = create(&controller, "one", wanted(&controller).await).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let id = answer["session_id"].as_str().unwrap().to_owned();
        assert_eq!(answer["initial_prompt_id"], format!("initial:{id}"));
        let hub = controller.hub();
        assert!(hub.is_actor_session(&id) && !hub.is_left_out(&id));
        let (mark, plans, rows) = kept(dir, &id);
        assert!(mark.unwrap().contains("moved"));
        assert_eq!((plans, rows.as_str()), (0, "[][]"));
        until("the first prompt arrives", async || {
            sent(&machine, &id) == 1
        })
        .await;
        // The same request again is the same session.
        let again = create(&controller, "one", wanted(&controller).await).await;
        assert_eq!(again, (StatusCode::CREATED, answer));
        assert_eq!(created(dir), std::slice::from_ref(&id));
        // The ledger takes the output of its worker in this process already.
        machine.echo(&id, &format!("initial:{id}"), "the first prompt");
        machine.say(&id, "answer", "an answer");
        machine.finish(&id);
        taken(&machine, &id).await;
        controller.end(End::Crash).await;
        // The catalog of the next Controller does not have the release of the worker.
        machine.lose_workers();
        id
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        assert!(controller.hub().is_actor_session(&id));
        machine.settled().await;
        assert_eq!(sent(&machine, &id), 1);
        // Off again: what is there stays, and the next one begins in the Hub.
        can_create(&controller, true).await;
        switch(&controller, dir, false).await;
        let (status, answer) = create(&controller, "two", wanted(&controller).await).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let next = answer["session_id"].as_str().unwrap();
        assert!(!controller.hub().is_actor_session(next));
        assert_eq!(kept(dir, next).0, None);
        assert!(controller.hub().is_actor_session(&id));
        controller.end(End::Release).await;
    });
    gone(dir);
}

#[test]
#[ignore = "the child process of the tests below"]
fn creates() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let machine = Machine::default();
    process(async {
        let controller = runs(&dir, &machine).await;
        can_create(&controller, std::env::var_os(FAILS).is_none()).await;
        switch(&controller, &dir, true).await;
        let answer = match std::env::var(ACTION) {
            Ok(action) => begins_as(&controller, &action).await,
            Err(_) => create(&controller, "one", wanted(&controller).await).await,
        };
        unreachable!("the kill comes first: {answer:?}");
    });
}

/// A session of the Hub with one answer and a draft, which can be forked.
async fn a_source(controller: &HubController, machine: &Machine, dir: &Path) {
    can_create(controller, true).await;
    switch(controller, dir, false).await;
    let (status, answer) = create(controller, "source", wanted(controller).await).await;
    assert_eq!(status, StatusCode::CREATED, "{answer}");
    let id = answer["session_id"].as_str().unwrap();
    until("the first prompt arrives", async || sent(machine, id) == 1).await;
    machine.echo(id, &format!("initial:{id}"), "the first prompt");
    machine.say(id, "answer", "an answer");
    machine.finish(id);
    taken(machine, id).await;
    let hub = controller.hub();
    until("the turn is over", async || {
        !hub.session_has_in_flight_prompt(id)
            && hub.session_info(id).unwrap().meta.status == crate::agent_model::Status::Running
    })
    .await;
    hub.set_agent_session_id(id, "native".to_owned());
    hub.observe_worker_background_level(id, 0, Some(Some(0)));
    hub.rename_session(id, "The source".to_owned());
    let caller = RequestCaller::Person;
    hub.add_draft(id, "a draft".to_owned(), Vec::new(), None, &caller);
    assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
}

/// Fork or copy the only session that is there, always with the same operation.
async fn begins_as(controller: &HubController, action: &str) -> (StatusCode, Value) {
    let hub = controller.hub();
    let named = |meta: &crate::core::SessionMeta| meta.title == "The source";
    let source = hub.session_list().into_iter().find(named).unwrap().id;
    let state = State(Arc::clone(controller.state()));
    let (auth, path) = (Extension(person(controller)), AtPath(source));
    let response = if action == "fork" {
        let request = serde_json::from_value(json!({"operation": "again"})).unwrap();
        fork::fork(state, auth, path, Json(request)).await
    } else {
        let request = json!({
            "operation": "again", "provider": CODEX, "provider_account_id": account(controller).await.unwrap(),
            "copy_workspace": false,
        });
        let request = serde_json::from_value(request).unwrap();
        fork::duplicate(state, auth, path, Json(request)).await
    };
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

/// It has the draft and the title of its source, and nothing was sent.
fn is_whole(controller: &HubController, dir: &Path, action: &str, answer: &Value) -> String {
    let hub = controller.hub();
    let id = answer["session_id"].as_str().unwrap().to_owned();
    assert!(
        hub.is_actor_session(&id) && !hub.is_left_out(&id),
        "{action}"
    );
    let [queue, drafts] = items_of(controller, &id);
    assert_eq!((queue.len(), drafts.len()), (0, 1), "{action}: {drafts:?}");
    assert!(drafts[0].starts_with("fork-draft:"), "{drafts:?}");
    let title = hub.session_info(&id).unwrap().meta.title;
    assert_eq!(title, format!("The source ({action})"));
    assert!(!hub.native_fork_staging(&id), "{action}");
    assert_eq!(created(dir).len(), 2, "{action}");
    assert!(kept(dir, &id).0.unwrap().contains("moved"), "{action}");
    id
}

#[test]
fn a_fork_and_a_copy_begin_at_their_actor_with_what_the_source_had() {
    for action in ["fork", "copy"] {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        process(seeded(dir, &machine));
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            a_source(&controller, &machine, dir).await;
            switch(&controller, dir, true).await;
            let (status, answer) = begins_as(&controller, action).await;
            assert_eq!(status, StatusCode::CREATED, "{action}: {answer}");
            let id = is_whole(&controller, dir, action, &answer);
            let (status, again) = begins_as(&controller, action).await;
            assert!(status.is_success(), "{action}: {again}");
            assert_eq!(is_whole(&controller, dir, action, &again), id);
            nothing_leaves(&machine, 1).await;
            controller.end(End::Release).await;
        });
        gone(dir);
    }
}

#[test]
fn a_kill_while_a_fork_or_a_copy_begins_needs_only_the_same_operation() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for action in ["fork", "copy"] {
        for point in [
            "after the plan of a birth",
            "after the settings of a birth",
            "before the birth commit",
            "after the birth commit",
            "after the birth mark",
        ] {
            let directory = tempfile::tempdir().unwrap();
            let (dir, machine) = (directory.path(), Machine::default());
            process(seeded(dir, &machine));
            gone(dir);
            process(async {
                let controller = runs(dir, &machine).await;
                a_source(&controller, &machine, dir).await;
                controller.end(End::Release).await;
            });
            gone(dir);
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&format!("{module}::creates"), "--exact", "--ignored"])
                .env(DIR, dir)
                .env(ACTION, action)
                .env(KILL_AT, point)
                .status()
                .unwrap();
            assert_eq!(status.signal(), Some(9), "{action}, {point}: {status}");
            gone(dir);
            let machine = Machine::default();
            process(async {
                let controller = runs(dir, &machine).await;
                can_create(&controller, true).await;
                switch(&controller, dir, true).await;
                let there = created(dir);
                let (status, answer) = begins_as(&controller, action).await;
                assert!(status.is_success(), "{action}, {point}: {answer}");
                let id = is_whole(&controller, dir, action, &answer);
                assert!(there.len() == 1 || there.contains(&id), "{action}, {point}");
                nothing_leaves(&machine, 0).await;
                controller.end(End::Release).await;
            });
            gone(dir);
        }
    }
}

/// The call that the source of a context change makes, as often as it likes.
#[test]
fn a_successor_begins_once_at_its_actor_or_not_at_all() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    gone(dir);
    let asks = async |controller: &HubController| {
        let mut request = wanted(controller).await;
        request.as_object_mut().unwrap().remove("initial_prompt");
        let mut request: crate::server::NewSessionRequest =
            serde_json::from_value(request).unwrap();
        request.seed.title = Some("Goes on".to_owned());
        let state = controller.state();
        successor(state, &person(controller), MOVED, BORN, request).await
    };
    process(async {
        let controller = runs(dir, &machine).await;
        can_create(&controller, true).await;
        switch(&controller, dir, false).await;
        let refused = asks(&controller).await;
        assert!(matches!(refused, Successor::NotBegun(_)), "{refused:?}");
        assert!(created(dir).is_empty());
        switch(&controller, dir, true).await;
        let births = &controller.state().session_maintenance.births;
        let silent = births.silence().await;
        assert_eq!(asks(&controller).await, Successor::Open);
        assert_eq!(asks(&controller).await, Successor::Open);
        drop(silent);
        let hub = controller.hub();
        until("its actor has it", async || !hub.is_left_out(BORN)).await;
        assert_eq!(asks(&controller).await, Successor::Begun);
        assert_eq!(hub.session_info(BORN).unwrap().meta.title, "Goes on");
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        assert_eq!(asks(&controller).await, Successor::Begun);
        assert_eq!(created(dir), [BORN]);
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

#[test]
fn a_kill_at_any_step_of_a_creation_makes_one_whole_session_or_none() {
    let (_, module) = module_path!().split_once("::").unwrap();
    // The point, whether there is a session afterwards, and whether its prompt
    // keeps its place in the queue.
    let kills = [
        ("after the plan of a birth", false, false),
        ("after the settings of a birth", true, false),
        ("before the birth commit", true, false),
        ("after the birth commit", true, true),
        ("after the birth mark", true, true),
    ];
    for (point, is_there, queued) in kills {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        process(seeded(dir, &machine));
        gone(dir);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&format!("{module}::creates"), "--exact", "--ignored"])
            .env(DIR, dir)
            .env(FAILS, "1")
            .env(KILL_AT, point)
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(9), "{point}: {status}");
        gone(dir);
        for start in 0..2 {
            process(async {
                let controller = runs(dir, &machine).await;
                let hub = controller.hub();
                let ids = created(dir);
                assert_eq!(ids.len(), usize::from(is_there), "{point}, start {start}");
                if let Some(id) = ids.first() {
                    assert!(hub.is_actor_session(id) && !hub.is_left_out(id), "{point}");
                    let first = vec![format!("initial:{id}")];
                    let rows = match queued {
                        true => [first, Vec::new()],
                        false => [Vec::new(), first],
                    };
                    assert_eq!(items_of(&controller, id), rows, "{point}, start {start}");
                    assert!(kept(dir, id).0.unwrap().contains("moved"), "{point}");
                }
                nothing_leaves(&machine, 0).await;
                controller.end(End::Crash).await;
            });
            gone(dir);
        }
        let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
        let query = "SELECT count(*) FROM session_births";
        let open: i64 = db.query_row(query, [], |row| row.get(0)).unwrap();
        assert_eq!(open, 0, "{point}");
    }
}

/// The ledger does not answer in time. The client hears which session it has, and
/// nobody else can do anything with it before its actor has it.
#[test]
fn a_creation_that_takes_long_is_one_session_and_refuses_every_command() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        can_create(&controller, true).await;
        switch(&controller, dir, true).await;
        let (state, hub) = (controller.state(), controller.hub());
        let silent = state.session_maintenance.births.silence().await;
        let (status, answer) = create(&controller, "one", wanted(&controller).await).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let id = answer["session_id"].as_str().unwrap().to_owned();
        let again = create(&controller, "one", wanted(&controller).await).await;
        assert_eq!(again, (StatusCode::CREATED, answer));
        assert_eq!(created(dir), std::slice::from_ref(&id));

        let shown = hub.session_list_for_client(|_| true).into_iter();
        let shown = shown
            .filter(|meta| meta.id == id)
            .map(|meta| meta.history_unavailable);
        assert!(
            shown.collect::<Vec<_>>()[0]
                .as_ref()
                .unwrap()
                .contains("being created")
        );
        let before = kept(dir, &id);
        assert!(before.0.as_ref().unwrap().contains("held"));
        let named = [id.clone()];
        assert!(
            session_trash::trash(state, &owner(), &[], &named)
                .await
                .is_err()
        );
        let _ = session_trash::delete_now(state, &id);
        session_trash::retention_pass(state, i64::MAX / 2).await;
        for command in [
            json!({"type": "cancel", "session_id": id}),
            json!({"type": "submit", "session_id": id, "text": "later", "cmid": "later"}),
            json!({"type": "add_draft", "session_id": id, "text": "later", "cmid": "note"}),
        ] {
            let (principal, person) = (owner(), RequestCaller::Person);
            let (command, mut held) = (command.to_string(), HashMap::new());
            let done =
                client_ws::handle_command(state, &principal, &person, &command, &mut held, None);
            assert!(!done.await, "{command}");
        }
        nothing_leaves(&machine, 0).await;
        assert_eq!(kept(dir, &id), before);

        drop(silent);
        until("its actor has it", async || !hub.is_left_out(&id)).await;
        until("the first prompt arrives", async || {
            sent(&machine, &id) == 1
        })
        .await;
        assert!(kept(dir, &id).0.unwrap().contains("moved"));
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// As in the Hub: the reason is there, and the prompt waits for a person.
#[test]
fn a_workspace_that_cannot_be_prepared_keeps_the_first_prompt() {
    let mut ends = Vec::new();
    for at_its_actor in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        process(seeded(dir, &machine));
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            can_create(&controller, false).await;
            switch(&controller, dir, at_its_actor).await;
            let (status, answer) = create(&controller, "one", wanted(&controller).await).await;
            assert_eq!(status, StatusCode::CREATED, "{answer}");
            let id = answer["session_id"].as_str().unwrap().to_owned();
            let hub = controller.hub();
            assert_eq!(hub.is_actor_session(&id), at_its_actor);
            let status = || hub.session_info(&id).unwrap().meta.status;
            until("the preparation failed", async || {
                status() == crate::agent_model::Status::Crashed
            })
            .await;
            nothing_leaves(&machine, 0).await;
            let [queue, drafts] = items_of(&controller, &id);
            assert_eq!((queue.len(), drafts.len()), (1, 0));
            ends.push((
                status(),
                hub.actor_view(&id).is_some_and(|view| view.paused),
            ));
            controller.end(End::Release).await;
        });
        gone(dir);
    }
    assert_eq!(ends[0], ends[1]);
}

/// Every switch that a person can set is on.
#[test]
fn the_switch_needs_the_host_and_never_takes_claude_or_antigravity() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let state = controller.state();
        let moves = moves(&controller, dir);
        std::fs::remove_file(dir.join(SESSIONS_FLOOR)).unwrap();
        let ask = |provider: &str, on: bool| {
            serde_json::from_value(json!({"provider": provider, "on": on})).unwrap()
        };
        let refused = moves.begin_at_actors(&ask(CODEX, true)).await.unwrap_err();
        assert!(refused.to_string().contains("rollback_release_unverified"));
        moves.begin_at_actors(&ask(CODEX, false)).await.unwrap();
        let_sessions_move(dir);
        for provider in ["claude-code", "antigravity", "pi"] {
            assert!(moves.begin_at_actors(&ask(provider, true)).await.is_err());
        }
        moves.begin_at_actors(&ask(CODEX, true)).await.unwrap();
        for provider in ["claude-code", "antigravity"] {
            let registration = registration(provider, BORN);
            let new = crate::server::session_births::New {
                registration: &registration,
                configuration: &Default::default(),
                inheritance: None,
                caller: &RequestCaller::Person,
                prompt: Some("the first prompt"),
                message: "initial:born".to_owned(),
                seed: &Default::default(),
            };
            let birth = crate::server::session_births::plan(state, new).await;
            assert!(birth.unwrap().is_none(), "{provider}");
            assert!(!controller.hub().is_actor_session(BORN));
        }
        assert_eq!(moves.births().await.unwrap()["open"], json!([]));
        // The host was changed afterwards: today's way, and no error.
        std::fs::remove_file(dir.join(SESSIONS_FLOOR)).unwrap();
        can_create(&controller, true).await;
        let (status, answer) = create(&controller, "one", wanted(&controller).await).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let id = answer["session_id"].as_str().unwrap();
        assert!(!controller.hub().is_actor_session(id));
        controller.end(End::Release).await;
    });
    gone(dir);
}
