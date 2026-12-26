//! A Controller that begins with the start of `serve` itself, after a transcript
//! moved. The other tests have a start of their own, which could be in a better
//! order than the real one.
//!
//! Each Controller has a runtime of its own, and nothing of it is left when the
//! next one starts, as after the end of a process.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use super::hub::{Gate, HubController, SERVICE};
use super::live_move::ended;
use super::machine::Machine;
use super::moved_session::{MOVED, OTHER, PROVIDER, texts, until};
use super::{Controller as _, End};
use crate::actor_ledger::Connection;
use crate::actor_runtime::EffectHandlers;
use crate::core::{Envelope, Event};
use crate::core_security::ControllerLock;
use crate::plugin_dir::PluginDir;
use crate::serve_args::ServeArgs;
use crate::server::capability_exposure::test_support::Fixture;
use crate::server::home_admission_http::startup::OpenedHomeAdmission;
use crate::server::persistence_lifetime::PersistenceLifetime;
use crate::server::principal::tests::{open_with, state};
use crate::server::session_actor::returning::Returns;
use crate::server::startup_restore::locate_domains;
use crate::server::transcript_moves::{Mover, TranscriptMoves};
use crate::server::{RuntimeHealth, open_persistence, peer_notices, provider_accounts};
use crate::store::fixtures::transcript_gate;

mod calls;
mod commands;
mod sessions;
mod unmoved;
mod watches;

/// Which releases the host lets in. Without this file no session moves.
const SESSIONS_FLOOR: &str = "sessions-floor.json";

/// What `serve` stops at its end.
pub(super) struct Served {
    lifetime: PersistenceLifetime,
    pub(super) home: OpenedHomeAdmission,
}

impl Served {
    /// In the order of `serve`.
    pub(super) async fn stop(mut self) {
        self.home.shutdown().await.unwrap();
        self.lifetime.finish(Ok(())).await.unwrap();
    }
}

fn args(dir: &Path) -> ServeArgs {
    let mut args = ServeArgs::test_plugin_check(&dir.join("data"));
    let config = dir.join("home.json");
    let home = serde_json::json!({"state_dir": state(dir)}).to_string();
    std::fs::write(&config, home).unwrap();
    args.home_admission_config = Some(config);
    let database = dir.join("matrix.sqlite");
    args.database_url = Some(format!("sqlite://{}", database.display()));
    args
}

/// Start as `serve` does. `moves` is a release that moves transcripts; one that
/// only reads them has to serve what the other one left.
pub(super) async fn serve(dir: &Path, machine: &Machine, moves: bool) -> HubController {
    serve_as(dir, machine, moves, false).await
}

/// The same, and with `actors` a release that runs the actors of sessions.
async fn serve_as(dir: &Path, machine: &Machine, moves: bool, actors: bool) -> HubController {
    let args = args(dir);
    std::fs::create_dir_all(&args.data_dir).unwrap();
    std::fs::write(args.data_dir.join("service-id"), SERVICE).unwrap();
    let plugins = PluginDir::open(&args.data_dir).unwrap();
    let mut lifetime = PersistenceLifetime::default();
    lifetime.install_lock(ControllerLock::acquire(&plugins).unwrap());
    if !moves {
        lifetime.move_nothing();
    }
    lifetime.set_session_actors(actors);
    let auth = provider_accounts::retirement::open_provider_auth(&args.data_dir).unwrap();
    let health = Arc::new(RuntimeHealth::default());
    let opened = open_persistence(
        &args,
        None,
        &plugins,
        (SERVICE, &auth),
        None,
        &health,
        &mut lifetime,
    );
    let opened = Box::pin(opened).await.unwrap();
    let store = opened.store.unwrap();
    locate_domains(&args, Some(&store)).await.unwrap();
    let (stop, shutdown) = watch::channel(false);
    let fixture = Fixture::assemble(
        tempfile::tempdir().unwrap(),
        store,
        Arc::new(peer_notices::tests::UnusedAgentApi),
        opened.hub,
        SERVICE,
        Some(shutdown.clone()),
        // Claude runs only on the Machine it is pinned to.
        &[format!("claude-code={}", super::login::MACHINE)],
        Some(dir),
    )
    .await;
    let sessions = actors.then(|| fixture.state.hub.clone());
    let home = open_with(dir, sessions).await;
    let ledger = home.service.ledger().await.unwrap();
    let store = fixture.state.store.as_ref().unwrap();
    store.connect_incidents(&ledger).await.unwrap();
    lifetime.connect_ledger(Some(&home), &fixture.state).await;
    if let Some(sessions) = &home.service.sessions {
        let gate = transcript_gate(dir);
        let effects = sessions.begin(&fixture.state, EffectHandlers::default(), gate);
        let effects = effects.await;
        home.service.start_actors(effects, shutdown.clone()).await;
        let (state, gate) = (
            &fixture.state,
            crate::session_rows::Gate::new(Default::default()),
        );
        // The Machine here has no connection that anybody could ask, so it counts as
        // one that was given up.
        let absent = crate::server::startup_tasks::RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT;
        let returns = Returns::begin_after(state, Arc::clone(sessions), gate, absent).await;
        returns.unwrap();
        let gate = crate::session_rows::Gate::new(dir.join(SESSIONS_FLOOR));
        let births = &state.session_maintenance.births;
        births.install(Arc::clone(sessions), gate, transcript_gate(dir));
    }
    let stops = (stop, shutdown, watch::channel(false).0);
    let writer = tokio::spawn(async {});
    let gate = Gate::default();
    let mut controller = HubController::run(fixture, machine, &gate, stops, writer).await;
    controller.served = Some(Served { lifetime, home });
    controller
}

/// The life of one Controller.
pub(super) fn process<T>(life: impl Future<Output = T>) -> T {
    run_on(tokio::runtime::Builder::new_multi_thread(), life)
}

/// Tokio supports a controlled clock only on a current-thread runtime.
/// Keep real sockets, blocking store threads and the same shutdown boundary.
fn observed_process<T>(life: impl Future<Output = T>) -> T {
    run_on(tokio::runtime::Builder::new_current_thread(), life)
}

fn run_on<T>(mut runtime: tokio::runtime::Builder, life: impl Future<Output = T>) -> T {
    let runtime = runtime.enable_all().build().unwrap();
    let left = runtime.block_on(Box::pin(life));
    runtime.shutdown_timeout(Duration::from_secs(10));
    left
}

/// The thread with the writer of a killed Controller ends a little later.
pub(super) fn gone(dir: &Path) {
    let plugins = PluginDir::open(&dir.join("data")).unwrap();
    for _ in 0..1_000 {
        if ControllerLock::acquire(&plugins).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the Controller before still runs");
}

pub(super) async fn taken(machine: &Machine, id: &str) {
    until("its events are taken", async || machine.unread(id) == 0).await;
}

pub(super) async fn turn(controller: &HubController, machine: &Machine, id: &str) {
    let before = machine.settled().await.len();
    controller.submit(MOVED, id, id).await;
    assert!(
        machine.wait_for(before + 1).await,
        "{}",
        controller.explain().await
    );
    machine.say(MOVED, id, &format!("answer to {id}"));
    machine.finish(MOVED);
    taken(machine, MOVED).await;
    let hub = controller.hub();
    until("the turn ends", async || {
        hub.handover_refusal(MOVED).is_none()
    })
    .await;
    assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
}

/// Move the session as the operator does.
pub(super) async fn shift(controller: &HubController, dir: &Path, to: &str) {
    shift_of(controller, dir, to, MOVED).await;
}

async fn shift_of(controller: &HubController, dir: &Path, to: &str, session: &str) {
    let home = &controller.served.as_ref().unwrap().home;
    let mover = Mover {
        store: controller.store(),
        hub: controller.hub(),
        machines: Arc::clone(&controller.state().runtime_router),
        ledger: home.service.ledger().await.unwrap(),
        gate: transcript_gate(dir),
        decide: Duration::from_secs(60),
        longest: parking_lot::Mutex::default(),
    };
    let moves = TranscriptMoves::with(mover, None);
    ended(&moves).await;
    let request = serde_json::json!({"to": to, "sessions": [session]});
    let request = serde_json::from_value(request).unwrap();
    moves.start(request).await.unwrap();
    let status = ended(&moves).await;
    assert_eq!(status["run"]["moved"], 1, "{status}");
    moves.shutdown().await;
}

/// The stored transcript, and what the Hub shows of it.
async fn shown(controller: &HubController) -> (Vec<Envelope>, Vec<Envelope>) {
    let store = controller.store();
    let page = store.history_page(MOVED, u64::MAX, 1_000).await;
    let (hub, _) = controller.hub().snapshot(MOVED).unwrap();
    (page.unwrap().0, hub)
}

/// Only the turns; a start may add a line of its own.
fn said(rows: &[Envelope]) -> Vec<(u64, serde_json::Value)> {
    let said = |row: &Envelope| match &row.event {
        Event::Update { update } => Some((row.seq, update.clone())),
        _ => None,
    };
    rows.iter().filter_map(said).collect()
}

/// What the main Store has in its own rows.
fn old_rows(dir: &Path) -> i64 {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    db.query_row(
        "SELECT count(*) FROM events WHERE session_id=?",
        [MOVED],
        |row| row.get(0),
    )
    .unwrap()
}

/// The old rows still exist after a move. A start that reads them would show
/// something else, and one that writes them would lose what came since.
fn spoil_old_rows(dir: &Path) {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let spoil = "UPDATE events SET payload=json_set(payload,'$.update.content.text','old row')
                 WHERE session_id=? AND json_extract(payload,'$.update.content.text') IS NOT NULL";
    assert!(db.execute(spoil, [MOVED]).unwrap() > 0);
}

/// Move, change, start, compare, change, start again, compare.
fn starts_after_a_move(to: &str) {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(async {
        let controller = HubController::start(dir, &machine).await;
        for id in [MOVED, OTHER] {
            controller.add_session_of(PROVIDER, id).await;
        }
        turn(&controller, &machine, "first").await;
        controller.end(End::Release).await;
    });
    if to == "main" {
        process(async {
            let controller = serve(dir, &machine, true).await;
            turn(&controller, &machine, "before").await;
            shift(&controller, dir, "home").await;
            turn(&controller, &machine, "in the ledger").await;
            controller.end(End::Release).await;
        });
        spoil_old_rows(dir);
    }
    let in_ledger = to == "home";
    let mut rows = 0;
    let mut before = process(async {
        let controller = serve(dir, &machine, true).await;
        turn(&controller, &machine, "second").await;
        shift(&controller, dir, to).await;
        rows = old_rows(dir);
        turn(&controller, &machine, "after the move").await;
        let shown = shown(&controller).await;
        controller.end(End::Release).await;
        shown
    });
    let (launches, mut prompts) = (machine.launches(), machine.delivered().len());
    for (n, how) in [End::Crash, End::Release, End::Crash]
        .into_iter()
        .enumerate()
    {
        if in_ledger {
            assert_eq!(old_rows(dir), rows, "nothing writes the old rows");
            spoil_old_rows(dir);
        }
        gone(dir);
        before = process(async {
            // The release before may be the one that is started again.
            let controller = serve(dir, &machine, n == 1).await;
            let hub = controller.hub();
            assert_eq!(hub.output_is_in_ledger(MOVED), in_ledger);
            assert!(!hub.output_is_in_ledger(OTHER));
            let now = shown(&controller).await;
            assert_eq!(said(&now.0), said(&before.0), "start {n}: the Store");
            assert_eq!(said(&now.1), said(&before.1), "start {n}: the Hub");
            let id = format!("after start {n}");
            turn(&controller, &machine, &id).await;
            let answers = texts(&controller.store(), "agent_message_chunk").await;
            assert_eq!(answers.last().unwrap(), &format!("answer to {id}"));
            assert!(!answers.iter().any(|text| text == "old row"));
            let shown = shown(&controller).await;
            controller.end(how).await;
            shown
        });
        prompts += 1;
        assert_eq!(machine.delivered().len(), prompts, "nothing else is sent");
        assert_eq!(machine.launches(), launches);
    }
    gone(dir);
}

#[test]
fn a_controller_start_finds_a_transcript_in_the_ledger() {
    starts_after_a_move("home");
}

#[test]
fn a_controller_start_finds_a_transcript_that_came_back() {
    starts_after_a_move("main");
}
