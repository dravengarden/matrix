//! Today's runtime: the Hub, its dispatcher, scheduler, store writer, account
//! gate and retry of held prompts, and the runtime connection to one Machine.
//! The gates are the production ones; nothing here bypasses them.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use agent_client_protocol::v1::schema::ContentBlock;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use super::login::{self, MACHINE};
use super::machine::Machine;
use super::real_start::Served;
use super::{Controller, End, cases};
use crate::account_controls::{AccountState, Transition};
use crate::acp::AgentCommand;
use crate::agent_model::Status;
use crate::core::{
    AutomationDispatchToken, DispatchReq, Hub, Outbound, PersistenceHealth, SessionMeta,
    SessionOrigin, SessionRegistration, StoreSink,
};
use crate::execution_environment::ExecutionBinding;
use crate::machine_protocol::{MACHINE_PROTOCOL_VERSION, MachineCapacity};
use crate::prompt_origin::RequestCaller;
use crate::remote_runtime::account_gate::{Admission, Failure};
use crate::remote_runtime::{RemoteBootstrap, RemoteRuntime};
use crate::server::background_jobs::moved_lane;
use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
use crate::server::persistence_lifetime::moved_output;
use crate::server::provider_accounts::controls::Starts;
use crate::server::{
    MACHINE_RECONNECT_SWEEP_INTERVAL, background_jobs, client_ws, peer_notices, provider_accounts,
    restore_hub_from_store, send_delivery, session_maintenance, startup_restore, startup_tasks,
};

pub(super) const SERVICE: &str = "svc-c1a0de5afe00000000000000000000c1";

/// A ledger that has transcripts, and the store writer's way to it.
pub(super) struct Transcripts {
    pub(super) home: std::path::PathBuf,
    pub(super) ledger: crate::actor_ledger::Ledger,
    pub(super) record: Arc<dyn moved_lane::Record>,
}

/// Stops prompts that left the queue, before their dispatch begins.
pub(super) struct Gate {
    /// For Controllers with moved sessions.
    pub(super) transcripts: Option<Transcripts>,
    /// Records its starts, as every real Controller does. Most cases crash more
    /// often than one, and must not be held back for it.
    starts: Option<Arc<Starts>>,
    open: watch::Sender<bool>,
    left: Arc<parking_lot::Mutex<Vec<Option<String>>>>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            transcripts: None,
            starts: None,
            open: watch::channel(true).0,
            left: Arc::default(),
        }
    }
}

impl Gate {
    pub(super) fn recording(starts: Arc<Starts>) -> Self {
        Self {
            starts: Some(starts),
            ..Self::default()
        }
    }

    pub(super) fn open(&self, open: bool) {
        self.open.send_replace(open);
    }

    /// Every prompt that has left a queue, also those of timers.
    pub(super) fn all_left(&self) -> Vec<Option<String>> {
        self.left.lock().clone()
    }

    /// How often `id` has left the queue.
    pub(super) fn left(&self, id: &str) -> usize {
        let left = self.left.lock();
        left.iter()
            .filter(|left| left.as_deref() == Some(id))
            .count()
    }
}

pub(super) struct HubController {
    fixture: Fixture,
    machine: Machine,
    stop: watch::Sender<bool>,
    stop_writer: watch::Sender<bool>,
    dispatcher: JoinHandle<()>,
    scheduler: JoinHandle<()>,
    writer: JoinHandle<()>,
    reconciler: Option<JoinHandle<()>>,
    starts: Option<Arc<Starts>>,
    /// Of a Controller that began as `serve` does. It has the writer.
    pub(super) served: Option<Served>,
}

pub(super) fn registration(provider: &str, session: &str) -> SessionRegistration {
    SessionRegistration {
        id: session.into(),
        provider: provider.into(),
        provider_version: "1.0.0".into(),
        provider_generation_digest: format!("sha256:{}", "a".repeat(64)),
        provider_account_id: crate::provider_account::ProviderAccountId::default(),
        provider_auth_generation: None,
        provider_behavior: Some(crate::provider::legacy_behavior(provider)),
        machine_id: MACHINE.into(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tasks/matrix".into(),
        title: session.into(),
        origin: SessionOrigin::Api,
        system: false,
        owner_user_id: Some(OWNER_ID.into()),
        owner_username: None,
    }
}

/// The account of `session` is refused, as in the cases of the Hub: through the
/// recorder that the Machine's connection calls when a worker reports it. Here
/// no turn has to fail first. Returns once the production gate holds.
pub(super) async fn hold_account(state: &Arc<crate::server::AppState>, session: &str) {
    let [_, error, _] = cases::refusals();
    let failure = Failure {
        session_id: session.into(),
        ending: format!("error: {error}"),
        auth_generation: None,
    };
    let recorder = provider_accounts::controls::refusal_recorder(&state.accounts);
    let stored = recorder(failure).expect("the account was refused");
    stored.await.unwrap();

    let store = state.store.as_ref().unwrap();
    let account = login::profile(store).await.account_id;
    let control = store.account_control(account.as_str()).await.unwrap();
    let held = control.expect("the hold is stored").state;
    assert_eq!(held, AccountState::VerificationRequired);
    let meta = state.hub.session_info(session).unwrap().meta;
    let gate = provider_accounts::controls::send_gate(&state.accounts);
    assert!(gate(&meta, false) == Admission::Held, "the gate is open");
    let parked = provider_accounts::controls::parked_reason(&state.accounts, &meta);
    assert!(parked.is_some(), "the queue goes on");
}

impl HubController {
    pub(super) fn state(&self) -> &Arc<crate::server::AppState> {
        &self.fixture.state
    }

    /// The Machine comes back: every session that exists starts in turn.
    pub(super) fn pace_starts(&self, gap: Duration) {
        let accounts = &self.fixture.state.accounts;
        provider_accounts::controls::set_start_gap(accounts, gap);
        provider_accounts::controls::machine_connects(accounts, MACHINE);
    }

    /// The signal of a release. What it stops is waited for by `end`.
    pub(super) fn begin_stop(&self) {
        self.stop.send_replace(true);
    }

    /// A session of another Provider, changed before anybody knows it.
    pub(super) async fn add_changed_session(
        &self,
        provider: &str,
        session: &str,
        change: impl FnOnce(&mut SessionMeta),
    ) {
        let hub = self.hub();
        let mut meta = Hub::prepare_session(registration(provider, session));
        change(&mut meta);
        self.store().insert_session(&meta).await.unwrap();
        assert!(hub.project_persisted_session(meta));
        hub.set_status(session, Status::Exited, None);
    }

    pub(super) fn hub(&self) -> Hub {
        self.fixture.state.hub.clone()
    }

    /// The Machine is gone, for the Controller too.
    pub(super) fn disconnect(&self) {
        self.machine.drop_connection();
        self.fixture.state.runtime_router.disconnect_all();
    }

    pub(super) fn store(&self) -> crate::store::Store {
        self.fixture.state.store.clone().unwrap()
    }

    /// Start with the state directory of a Home, which may have the library.
    pub(super) async fn start_with(
        directory: &Path,
        machine: &Machine,
        home: Option<std::path::PathBuf>,
    ) -> Self {
        Self::start_held(directory, machine, home, &Gate::default()).await
    }

    /// Prompts that left the queue get no further while `gate` is closed.
    pub(super) async fn start_held(
        directory: &Path,
        machine: &Machine,
        home: Option<std::path::PathBuf>,
        gate: &Gate,
    ) -> Self {
        let database = directory.join("matrix.sqlite");
        let restarted = database.exists();
        let url = format!("sqlite://{}?mode=rwc", database.display());
        let health = Arc::new(PersistenceHealth::default());
        let (sink, writes) = StoreSink::channel(1_024, health.clone());
        let hub = Hub::with_store(Some(sink));
        let (stop, shutdown) = watch::channel(false);
        let (stop_writer, writer_shutdown) = watch::channel(false);
        let fixture = Fixture::build_fixture(
            Arc::new(peer_notices::tests::UnusedAgentApi),
            hub.clone(),
            SERVICE,
            Some(&url),
            Some(shutdown.clone()),
            // Claude runs only on the Machine it is pinned to.
            &[format!("claude-code={MACHINE}")],
            // An existing catalog also means the database has its owner already.
            restarted.then_some(directory),
        )
        .await;
        let state = &fixture.state;
        let store = state.store.clone().unwrap();
        let mut lane = None;
        if let Some(Transcripts {
            home,
            ledger,
            record,
        }) = &gate.transcripts
        {
            store.locate_transcripts(home.clone()).await.unwrap();
            // As the real start, which goes on without the ledger.
            if let Err(error) = store.settle_transcript_marks().await {
                tracing::error!(error = %format!("{error:#}"), "the marks are not settled");
            }
            store.hold_fork_rows_in(ledger.clone());
            if let Err(error) = store.settle_fork_holds(None).await {
                tracing::error!(error = %format!("{error:#}"), "the holds are not settled");
            }
            let (reports, told) = mpsc::unbounded_channel();
            lane = Some(moved_lane::LaneConfig {
                record: Arc::clone(record),
                reports,
                limits: moved_lane::Limits::default(),
            });
            let machines = Arc::clone(&state.runtime_router);
            tokio::spawn(moved_output::tell_hub(told, hub.clone(), machines));
        }
        tokio::spawn(hub.show_stored_rows_only());
        let writer = tokio::spawn(background_jobs::run_store_writer_with_lane(
            store.clone(),
            writes,
            health,
            writer_shutdown,
            Some(hub.store_ack_sink()),
            lane,
        ));
        if !restarted {
            login::sign_in(&store, directory).await;
        }
        store.locate_catalog(home.clone()).await.unwrap();
        store.locate_library(home, None).await.unwrap();
        restore_hub_from_store(&store, &hub).await.unwrap();
        let stops = (stop, shutdown, stop_writer);
        Self::run(fixture, machine, gate, stops, writer).await
    }

    /// What follows once the Hub is restored.
    pub(super) async fn run(
        fixture: Fixture,
        machine: &Machine,
        gate: &Gate,
        (stop, shutdown, stop_writer): (
            watch::Sender<bool>,
            watch::Receiver<bool>,
            watch::Sender<bool>,
        ),
        writer: JoinHandle<()>,
    ) -> Self {
        let state = &fixture.state;
        let (hub, store) = (state.hub.clone(), state.store.clone().unwrap());
        let (dispatch, mut left) = mpsc::channel::<DispatchReq>(1_024);
        hub.set_dispatch_tx(dispatch);
        let (pass, requests) = mpsc::channel::<DispatchReq>(1_024);
        let (wait, mut waiting) = mpsc::channel::<DispatchReq>(1_024);
        let mut open = gate.open.subscribe();
        let seen = Arc::clone(&gate.left);
        // Counted at once, also behind a prompt that is held.
        tokio::spawn(async move {
            while let Some(request) = left.recv().await {
                seen.lock().push(request.cmid.clone());
                if wait.send(request).await.is_err() {
                    return;
                }
            }
        });
        tokio::spawn(async move {
            while let Some(request) = waiting.recv().await {
                if open.wait_for(|open| *open).await.is_err() || pass.send(request).await.is_err() {
                    return;
                }
            }
        });
        let scheduler =
            startup_tasks::start_scheduler(&hub, Some(&store), &state.runtime_health).await;
        if let Some(starts) = &gate.starts {
            starts.apply(&state.accounts);
        }
        provider_accounts::controls::start(&state.accounts);
        session_maintenance::start(state);
        startup_restore::spawn_history_recovery(&hub, Some(&store), &shutdown);
        let dispatcher = tokio::spawn(background_jobs::run_dispatcher(
            Arc::clone(state),
            requests,
            shutdown,
        ));
        let mut controller = Self {
            fixture,
            machine: machine.clone(),
            stop,
            stop_writer,
            dispatcher,
            scheduler,
            writer,
            reconciler: None,
            starts: gate.starts.clone(),
            served: None,
        };
        controller.attach().await;
        hub.finalize_runtime_reconciliation();
        controller.reconciler = Some(tokio::spawn(async move {
            // A session without its history is judged once that is there.
            while hub.runtime_reconciliation_pending() {
                tokio::time::sleep(MACHINE_RECONNECT_SWEEP_INTERVAL).await;
                hub.finalize_runtime_reconciliation();
            }
        }));
        controller
    }

    /// As every live session: on a named account, since Claude's default
    /// account is retired, and on the Machine Claude is pinned to.
    async fn registration(&self, session: &str) -> SessionRegistration {
        let store = self.fixture.state.store.as_ref().unwrap();
        let profile = login::profile(store).await;
        SessionRegistration {
            id: session.into(),
            provider: "claude-code".into(),
            provider_version: profile.provider_version,
            provider_generation_digest: profile.generation_digest,
            provider_account_id: profile.account_id,
            provider_auth_generation: Some(profile.generation),
            provider_behavior: Some(crate::provider::legacy_behavior("claude-code")),
            machine_id: MACHINE.into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tasks/matrix".into(),
            title: session.into(),
            origin: SessionOrigin::Api,
            system: false,
            owner_user_id: Some(OWNER_ID.into()),
            owner_username: None,
        }
    }

    /// Create the session of an automation's run and send its prompt, as
    /// `Launch::send` does once the run is bound.
    pub(super) async fn start_run(&self, session: &str) -> Result<(), String> {
        let prompt = self.prepare_run(session).await;
        self.fixture.state.supervisor.send(session, prompt)
    }

    /// As [`Self::start_run`], once the account lets a run start.
    pub(super) async fn start_run_in_turn(&self, session: &str) {
        let state = &self.fixture.state.accounts;
        let account = login::profile(&self.store()).await.account_id;
        let turn = loop {
            match provider_accounts::controls::run_turn(state, "claude-code", &account) {
                Ok(turn) => break turn.expect("a run of Claude takes a turn"),
                Err(wait) => tokio::time::sleep(wait).await,
            }
        };
        self.start_run(session).await.unwrap();
        drop(turn);
    }

    /// The session of a run and its prompt, which may be sent once.
    pub(super) async fn prepare_run(&self, session: &str) -> AgentCommand {
        let state = &self.fixture.state;
        let mut registration = self.registration(session).await;
        let digest = registration.provider_generation_digest.clone();
        let binding = serde_json::json!({
            "schema": 1,
            "phase": "automation_run",
            "automation_id": "auto_1",
            "run_id": format!("arun_{session}"),
            "revision_id": "arev_1",
            "session_id": session,
            "execution_machine_id": MACHINE,
            "runtime_machine_id": MACHINE,
            "workspace_id": null,
            "workspace_incarnation_id": "winc_1",
            "cwd": registration.cwd,
            "profile": "read_only_v1",
            "provider_generation_digest": digest,
            "target_executor_digest": digest,
        });
        registration.execution_binding = Some(ExecutionBinding::from_record(binding));
        let meta = Hub::prepare_session(registration);
        self.store().insert_session(&meta).await.unwrap();
        assert!(state.hub.project_persisted_session(meta));
        assert!(state.hub.is_automation_run(session));
        let blocks = vec![ContentBlock::from("scheduled work".to_owned())];
        let content = serde_json::to_vec(&blocks).unwrap();
        let command_id = format!("auto:{session}");
        state.hub.register_automation_dispatch_token(
            session,
            AutomationDispatchToken {
                run_id: format!("arun_{session}"),
                turn_id: "aturn_1".into(),
                command_id: command_id.clone(),
                content_digest: crate::automations::sha256_prefixed(&content),
            },
        );
        AgentCommand::Prompt(blocks, Some(command_id), None)
    }

    async fn attach(&self) {
        let stream = self.machine.connect();
        let bootstrap = RemoteBootstrap::from_stream("/nonexistent/broker.sock".into(), stream)
            .await
            .unwrap();
        let state = &self.fixture.state;
        let store = state.store.as_ref().unwrap();
        // Connected as `machine_connection` connects an enrolled Machine.
        let recipient = store.machine_encryption_public_key(MACHINE).await.unwrap();
        let runtime = RemoteRuntime::connecting(
            state.hub.clone(),
            MACHINE.into(),
            "/nonexistent/broker.sock".into(),
            "test-generation".into(),
            state.provider_auth.clone(),
            MACHINE_PROTOCOL_VERSION,
            recipient,
        );
        runtime.attach_highwaters(state.runtime_router.highwaters_for(MACHINE, "key"));
        runtime.attach_adoption_catalog(Arc::clone(&state.provider_catalog));
        runtime.attach_native_admission(MACHINE.into(), store.clone());
        runtime.set_turn_end_listener(provider_accounts::controls::turn_end_listener(
            &state.accounts,
        ));
        runtime.set_account_gate(
            provider_accounts::controls::send_gate(&state.accounts),
            provider_accounts::controls::refusal_recorder(&state.accounts),
        );
        runtime.set_start_brake(provider_accounts::controls::start_brake(&state.accounts));
        runtime.set_btw_controls(
            client_ws::side_question_gate(state),
            provider_accounts::controls::side_question::listener(&state.accounts),
        );
        provider_accounts::controls::machine_connects(&state.accounts, MACHINE);
        state
            .runtime_router
            .install(MACHINE.into(), Arc::clone(&runtime));
        // The Machine reports its worker slots when it connects.
        let capacity = MachineCapacity {
            max_sessions: 100,
            draining: false,
        };
        state
            .session_maintenance
            .observe_capacity(MACHINE, capacity);
        runtime.start(bootstrap);
        // The fake Machine gives one connection. Unread output of a worker can make
        // the runtime want another one, which never comes.
        let connects = async {
            while !runtime.connected() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(60), connects)
            .await
            .expect("the runtime connects to the Machine");
    }
}

impl HubController {
    /// A signal of the account's backend puts it in `state`.
    pub(super) async fn signal_account(&self, state: AccountState, until_ms: Option<i64>) {
        let controls = &self.fixture.state;
        let store = controls.store.as_ref().unwrap();
        let account = login::profile(store).await.account_id;
        let signal = Transition {
            state,
            reason: state.as_str().into(),
            stop_units: false,
            until_ms,
        };
        let written = provider_accounts::controls::of(&controls.accounts)
            .unwrap()
            .raise(account.as_str(), OWNER_ID, "claude-code", &signal)
            .await
            .unwrap();
        assert!(written, "{state:?}");
    }
}

impl Controller for HubController {
    async fn start(directory: &Path, machine: &Machine) -> Self {
        Self::start_with(directory, machine, None).await
    }

    async fn add_session(&self, session: &str) {
        let state = &self.fixture.state;
        state.hub.create_session(self.registration(session).await);
        let meta = state.hub.session_info(session).unwrap().meta;
        state
            .store
            .as_ref()
            .unwrap()
            .insert_session(&meta)
            .await
            .unwrap();
        // Its first prompt starts the worker, as for any sleeping session.
        state.hub.set_status(session, Status::Exited, None);
    }

    async fn add_session_of(&self, provider: &str, session: &str) {
        let state = &self.fixture.state;
        state.hub.create_session(registration(provider, session));
        let meta = state.hub.session_info(session).unwrap().meta;
        let store = state.store.as_ref().unwrap();
        store.insert_session(&meta).await.unwrap();
        state.hub.set_status(session, Status::Exited, None);
    }

    async fn submit(&self, session: &str, id: &str, text: &str) {
        let hub = &self.fixture.state.hub;
        // A quiet session is loaded first, as the prompt API does.
        hub.ensure_resident(session, "session_prompt")
            .await
            .unwrap();
        hub.submit(
            session,
            text.into(),
            Vec::new(),
            Some(id.into()),
            &RequestCaller::Person,
        );
    }

    async fn cancel(&self, session: &str, id: &str) {
        let hub = &self.fixture.state.hub;
        assert!(hub.withdraw_queued_by_cmid(session, id), "{id} is queued");
    }

    async fn store_overdue_wakeup(&self, session: &str, text: &str) {
        let store = self.fixture.state.store.as_ref().unwrap();
        store.upsert_wakeup(session, 1, text).await.unwrap();
    }

    async fn set_timers(&self, session: &str, at_ms: i64) {
        let state = &self.fixture.state;
        let store = state.store.as_ref().unwrap();
        store.upsert_wakeup(session, at_ms, "wakeup").await.unwrap();
        state.hub.rearm_wakeup(session, at_ms, "wakeup".into());
        state.hub.schedule_draft(
            session,
            None,
            Some(format!("{session}-draft-{at_ms}")),
            "scheduled draft".into(),
            Vec::new(),
            at_ms,
            crate::core::Delivery::Back,
            &RequestCaller::Person,
        );
    }

    fn timers_queued(&self, session: &str) -> bool {
        // Firing removes the draft before its dispatch has necessarily returned.
        // The stored rows alone may also lag the live queue.
        let hub = &self.fixture.state.hub;
        let info = hub.session_info(session).unwrap();
        if info.queue_count != 2
            || info.drafts_count != 0
            || info.meta.status == Status::Busy
            || hub.session_has_in_flight_prompt(session)
        {
            return false;
        }
        let (queue, drafts) = hub.queue_and_drafts(session, |_| true).unwrap();
        drafts.is_empty()
            && queue.len() == 2
            && queue.iter().any(|row| row.text == "wakeup")
            && queue.iter().any(|row| row.text == "scheduled draft")
    }

    async fn trash(&self, session: &str, trashed: bool) {
        let hub = &self.fixture.state.hub;
        let actor = crate::session_folders::FolderActor::local();
        let sessions = [session.to_owned()];
        if trashed {
            hub.trash_items(&actor, &[], &sessions, 1).unwrap();
        } else {
            hub.restore_items(&actor, &[], &sessions).unwrap();
        }
        let stored = hub.session_store_barrier(session).unwrap();
        assert!(stored.await.unwrap().unwrap());
    }

    async fn sign_in_again(&self) {
        login::sign_in_again(self.fixture.state.store.as_ref().unwrap()).await;
    }

    async fn lose_holds(&self) {
        let store = self.fixture.state.store.as_ref().unwrap();
        let lose = "DELETE FROM provider_account_controls";
        store.execute_for_test(lose).await.unwrap();
    }

    async fn begin_sign_in(&self) -> login::Started {
        login::begin_again(self.fixture.state.store.as_ref().unwrap()).await
    }

    async fn finish_sign_in(&self, started: login::Started) {
        login::finish(self.fixture.state.store.as_ref().unwrap(), started).await;
    }

    async fn steer(&self, session: &str, id: &str) {
        let state = &self.fixture.state;
        let Some(Outbound::SyncPatch { value, .. }) = state.hub.queue_resync(session) else {
            panic!("no queue of {session}");
        };
        let queue = value["queue"].as_array().unwrap();
        let row = queue.iter().find(|row| row["cmid"] == id);
        let row = row.expect("the message is queued");
        let request = serde_json::json!({
            "text": row["text"], "delivery": "current_turn", "operation": "steer-queued",
            "consume_source": {"kind": "queued", "id": row["id"]},
        });
        let _ = send_delivery::submit(
            Arc::clone(state),
            session.into(),
            RequestCaller::Person,
            serde_json::from_value(request).unwrap(),
        )
        .await;
    }

    async fn interrupt(&self, session: &str, text: &str) -> Option<String> {
        let state = &self.fixture.state;
        let target = state.supervisor.delivery_target(session);
        let request = serde_json::json!({
            "text": text, "delivery": "interrupt", "operation": format!("interrupt-{}", text.len()),
            "target": target.expect("a turn runs"),
        });
        let before = self.machine.cancelled();
        let sent = send_delivery::submit(
            Arc::clone(state),
            session.into(),
            RequestCaller::Person,
            serde_json::from_value(request).unwrap(),
        );
        // The turn never confirms its cancellation, so that is not waited for.
        // The request itself has to get this far, however slow the host is.
        let cancelled = async {
            while self.machine.cancelled() == before {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let answer = async {
            tokio::select! {
                answer = sent => Some(answer),
                () = cancelled => None,
            }
        };
        let answer = tokio::time::timeout(Duration::from_secs(60), answer)
            .await
            .expect("neither an answer nor a cancellation")?;
        let answer = axum::body::to_bytes(answer.into_body(), 16 * 1024).await;
        let answer: serde_json::Value = serde_json::from_slice(&answer.unwrap()).unwrap();
        assert_eq!(answer["status"], "not_delivered", "{answer}");
        Some(answer["error"].as_str().unwrap().to_owned())
    }

    async fn ask_aside(&self, session: &str, question: &str) {
        let ask = serde_json::json!({
            "type": "btw_ask", "session_id": session, "request_id": "aside",
            "conversation_id": "aside", "question": question, "history": [],
        });
        let ask = serde_json::from_value(ask).unwrap();
        client_ws::side_question(&self.fixture.state, &RequestCaller::Person, ask).unwrap();
    }

    async fn stall_account_writes(&self) -> Box<dyn std::any::Any> {
        let accounts = &self.fixture.state.accounts;
        Box::new(provider_accounts::controls::stall_writes(accounts).await)
    }

    async fn run_short_of_memory(&self) {
        let hub = &self.fixture.state.hub;
        for session in hub.session_list() {
            if session.resource_wait.is_some() {
                session_maintenance::wait(hub, &session.id, "waiting for memory");
            }
        }
    }

    fn start_without_gap(&self) {
        provider_accounts::controls::set_start_gap(&self.fixture.state.accounts, Duration::ZERO);
    }

    async fn release_account(&self) {
        // What the owner's `clear` writes.
        let state = &self.fixture.state;
        let store = state.store.as_ref().unwrap();
        let account = login::profile(store).await.account_id;
        let held = store.account_control(account.as_str()).await.unwrap();
        let held = held.expect("the account has a control record");
        provider_accounts::controls::of(&state.accounts)
            .unwrap()
            .enter(
                &held,
                AccountState::Ok,
                "owner_clear",
                None,
                Some(held.revision),
                false,
            )
            .await
            .unwrap();
    }

    async fn reconnect(&mut self, machine: &Machine) {
        machine.drop_connection();
        self.attach().await;
    }

    fn seen(&self, session: &str, text: &str) -> (usize, usize, usize) {
        let hub = &self.fixture.state.hub;
        let (queue, drafts) = hub.queue_and_drafts(session, |_| true).unwrap();
        let count = |rows: &[crate::core::QueuedMessage]| {
            rows.iter().filter(|row| row.text == text).count()
        };
        let (log, _) = hub.snapshot(session).unwrap();
        let said = |entry: &&crate::core::Envelope| {
            matches!(&entry.event, crate::core::Event::Update { update }
                if update["sessionUpdate"] == "user_message_chunk"
                    && update["content"]["text"] == text)
        };
        let transcript = log.iter().filter(said).count();
        (count(&queue), count(&drafts), transcript)
    }

    fn edit_drafts(&self, session: &str, text: &str) {
        let hub = &self.fixture.state.hub;
        let (_, drafts) = hub.queue_and_drafts(session, |_| true).unwrap();
        for draft in drafts {
            let person = &RequestCaller::Person;
            assert!(hub.edit_draft(session, &draft.id, text.into(), Vec::new(), person));
        }
    }

    async fn settle_handoffs(&self, absent: bool) -> bool {
        let state = &self.fixture.state;
        let mut left = true;
        let mut handoffs = startup_tasks::lost_handoffs::LostHandoffs::default();
        // A parked prompt is settled once its draft is stored.
        for _ in 0..20 {
            let settled = |id: &str| {
                let runtime = state.runtime_router.runtime(id);
                absent || runtime.is_some_and(|runtime| runtime.inventory_settled())
            };
            let (store, router) = (state.store.as_ref(), &state.runtime_router);
            let next = handoffs.settle(&state.hub, store, router, settled).await;
            left = next.is_some();
            if !left {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        left
    }

    fn drafts(&self, session: &str) -> usize {
        self.fixture
            .state
            .hub
            .session_info(session)
            .unwrap()
            .drafts_count
    }

    async fn explain(&self) -> String {
        let hub = &self.fixture.state.hub;
        let mut lines = Vec::new();
        for session in hub.session_list().iter().take(5) {
            let info = hub.session_info(&session.id).unwrap();
            let log = hub.snapshot(&session.id).map(|(log, _)| log);
            lines.push(format!(
                "{} {:?} {:?} queued {} drafts {} waits {:?} log {:?}",
                session.id,
                info.meta.status,
                info.meta.history_unavailable,
                info.queue_count,
                info.drafts_count,
                info.meta.resource_wait,
                log.unwrap_or_default()
                    .iter()
                    .rev()
                    .take(4)
                    .collect::<Vec<_>>()
            ));
        }
        let pump = |machine: &str| {
            let runtime = self.fixture.state.runtime_router.runtime(machine)?;
            Some(format!("{:?}", runtime.pump_progress()))
        };
        lines.extend(pump(MACHINE));
        // A refused dispatch says why here.
        let store = self.fixture.state.store.as_ref().unwrap();
        lines.push(format!("{:?}", store.runtime_incidents(3).await));
        lines.join("\n")
    }

    async fn end(self, how: End) {
        let router = &self.fixture.state.runtime_router;
        if let Some(reconciler) = &self.reconciler {
            reconciler.abort();
        }
        match how {
            End::Crash => {
                self.writer.abort();
                self.dispatcher.abort();
                self.scheduler.abort();
                self.machine.drop_connection();
                // The dead process must not reach the next one's Machine.
                router.disconnect_all();
                // Its writer stops where it is.
                drop(self.served);
            }
            End::Release | End::Cut => {
                if let Some(starts) = &self.starts {
                    starts.stopping();
                }
                self.stop.send_replace(true);
                router.disconnect_all();
                self.scheduler.abort();
                if matches!(how, End::Cut) {
                    self.dispatcher.abort();
                } else {
                    self.dispatcher.await.unwrap();
                }
                self.stop_writer.send_replace(true);
                self.writer.await.unwrap();
                if let Some(served) = self.served {
                    served.stop().await;
                }
                self.machine.drop_connection();
            }
        }
    }
}

#[tokio::test]
async fn a_firing_draft_is_not_yet_queued_for_trash() {
    use super::moved_session::until;

    let directory = tempfile::tempdir().unwrap();
    let (machine, gate) = (Machine::default(), Gate::default());
    gate.open(false);
    let controller = HubController::start_held(directory.path(), &machine, None, &gate).await;
    let session = "claude";
    controller.add_session(session).await;
    machine.drop_connection();
    let hub = controller.hub();
    // Force the draft to leave first and hold it before the dispatcher.
    hub.schedule_draft(
        session,
        None,
        Some("claude-draft-1".into()),
        "scheduled draft".into(),
        Vec::new(),
        1,
        crate::core::Delivery::Back,
        &RequestCaller::Person,
    );
    until("draft left", async || !gate.all_left().is_empty()).await;
    controller.store_overdue_wakeup(session, "wakeup").await;
    hub.rearm_wakeup(session, 1, "wakeup".into());
    until("wakeup queued", async || {
        controller.seen(session, "wakeup").0 == 1
    })
    .await;

    // The old precondition is true while Trash must still refuse.
    assert_eq!(controller.drafts(session), 0);
    assert!(machine.delivered().is_empty());
    assert!(hub.session_has_in_flight_prompt(session));
    assert!(!controller.timers_queued(session));
    let actor = crate::session_folders::FolderActor::local();
    let error = hub
        .trash_items(&actor, &[], &[session.into()], 1)
        .unwrap_err();
    assert!(error.contains("is working"), "{error}");

    gate.open(true);
    cases::wait_for_queued_timers(&controller, session).await;
    assert!(machine.delivered().is_empty());
    controller.trash(session, true).await;
    controller.end(End::Crash).await;
}
