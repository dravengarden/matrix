//! A session goes from a real Hub and Store to its actor and back. No prompt
//! leaves: the effects have no handler, and the Hub's dispatcher is the test.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use serde_json::{Value, json};
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};

use super::{moves::Moves, rehearsal::Start, *};
use crate::{
    actor_ledger::{CoreTx, WriteClass},
    actor_runtime::{
        Turn,
        tests::{Backend, Executor, Host, open, request},
    },
    core::{
        DispatchReq, Hub, PersistenceHealth, PromptAdmission, Returning, SessionOrigin, Status,
        StoreSink,
    },
    matrix_session_rules::{
        Status as RuleStatus,
        configuration::Selection,
        session::{Command as Rule, Context as Ctx, Event, Kind, New, Origin, Text as Given},
        work::{Command as ToSession, NoticeSource},
    },
    model::{QueuedMessage, settings_keys as keys},
    prompt_origin::{DeliveryOrigin, PromptDispatchRecord, RequestCaller},
    remote_runtime::RemoteRuntime,
    runtime_router::RuntimeRouter,
    serve_args::ServeArgs,
    server::{
        background_jobs,
        peer_notices::tests::worker,
        principal::tests::store,
        restore_hub_from_store,
        session_actor::{Command, SessionActor, reports::Reports, sought},
        startup_restore::{locate_domains, locate_moved, locate_records},
    },
    session_import::StoredSession,
    store::{
        ApprovalDecision, ApprovalDecisionInput, ApprovalNoticeInput, ApprovalScopeKind,
        ApprovalState, NewApproval, RecordApprovalOutcome, Store,
    },
    transcript::sqlite::TranscriptTables,
};

mod account;
mod at_rest;
mod delegation;
mod editing;
mod held_prompts;
mod holds;
mod providers;
mod trash;
mod wakeups;

const S: &str = "sess-1";
const SCOPE: &str = "owner/session";
const DUE: i64 = 4_000_000_000_000;

pub(in crate::server) struct Desk {
    pub store: Store,
    pub hub: Hub,
    pub host: Arc<Host>,
    pub router: Arc<RuntimeRouter>,
    left: mpsc::Receiver<DispatchReq>,
    stop: watch::Sender<bool>,
    writer: JoinHandle<()>,
    ops: u64,
    dir: tempfile::TempDir,
    /// The Home whose ledger has the transcripts that moved before.
    pub ledger_copy: Option<PathBuf>,
}

/// The copy of the Home, if there is one.
fn ledger_in(copy: &Path) -> Option<PathBuf> {
    let home = copy.join("ledger");
    home.join("home.sqlite3").exists().then_some(home)
}

/// Tell the Store of a copy what is in the ledger beside it, with every step of a
/// start that does so. The restore refuses a Store whose folders have moved to a
/// ledger that it does not know. Not here: the marks of sessions, which are in the
/// ledger of the test, and the sign-ins, which are in a file that nobody copies.
async fn locate(store: &Store, copy: &Path) {
    let mut args = ServeArgs::test_plugin_check(copy);
    if let Some(home) = ledger_in(copy) {
        store.locate_transcripts(home.clone()).await.unwrap();
        store.settle_transcript_marks().await.unwrap();
        let config = copy.join("home.json");
        std::fs::write(&config, json!({"state_dir": home}).to_string()).unwrap();
        args.home_admission_config = Some(config);
    }
    locate_moved(&args, store).await.unwrap();
    locate_records(&args, store).await.unwrap();
    locate_domains(&args, Some(store)).await.unwrap();
}

/// A Hub whose changes are stored.
fn hub_of(store: &Store, stopped: watch::Receiver<bool>) -> (Hub, JoinHandle<()>) {
    let health = Arc::new(PersistenceHealth::default());
    let (sink, writes) = StoreSink::channel(1_024, health.clone());
    let hub = Hub::with_store(Some(sink));
    let writer = background_jobs::run_store_writer_with_acks(
        store.clone(),
        writes,
        health,
        stopped,
        Some(hub.store_ack_sink()),
    );
    (hub, tokio::spawn(writer))
}

fn row(id: &str, cmid: Option<&str>) -> Value {
    json!({
        "id": id, "text": format!("text of {id}"), "content": [], "cmid": cmid,
        "origin": {"kind": "owner"}, "initiator": {"kind": "owner"},
    })
}

fn draft(id: &str, cmid: Option<&str>) -> Value {
    let mut row = row(id, cmid);
    row["initiator"] = Value::Null;
    row
}

fn rows_of(rows: &[Value]) -> Vec<QueuedMessage> {
    serde_json::from_value(json!(rows)).unwrap()
}

/// What a session has when it wants to move.
#[derive(Default)]
pub(in crate::server) struct Seed {
    queue: Vec<Value>,
    drafts: Vec<Value>,
    settings: Vec<(&'static str, Value)>,
    sent: Vec<(&'static str, bool)>,
}

impl Desk {
    pub async fn new(seed: Seed) -> Self {
        let desk = Self::for_provider(tempfile::tempdir().unwrap(), "codex").await;
        desk.seed(seed).await;
        desk
    }

    async fn for_provider(dir: tempfile::TempDir, provider: &str) -> Self {
        let store = store(dir.path()).await;
        let machine = "INSERT OR IGNORE INTO
            machines(id,display_name,connection_mode,platform,architecture)
            VALUES ('local','Local','outbound_wss','linux','x86_64')";
        store.execute_for_test(machine).await.unwrap();
        let desk = Self::open(store, dir).await;
        desk.create(S, provider).await;
        let runtime = RemoteRuntime::for_test(desk.hub.clone(), vec![worker(S, "running")]);
        desk.router.install("local".into(), runtime);
        desk
    }

    /// The Hub of a real start, without any Machine.
    pub async fn on_copy(copy: &Path) -> Self {
        let dir = tempfile::tempdir_in(copy).unwrap();
        let store = store(copy).await;
        locate(&store, copy).await;
        let mut desk = Self::open(store, dir).await;
        desk.ledger_copy = ledger_in(copy);
        restore_hub_from_store(&desk.store, &desk.hub)
            .await
            .unwrap();
        desk.flushed().await;
        desk
    }

    /// The Store as a second start sees it, with the ledger of this test, until
    /// every session is there. No Machine connects.
    pub(super) async fn start(&self, copy: &Path) -> Start {
        self.flushed().await;
        let clock = Instant::now();
        let store = store(copy).await;
        store.runs_session_actors();
        let home = self.dir.path().join("home");
        store.settle_session_marks(Some(home), None).await.unwrap();
        locate(&store, copy).await;
        let (stop, stopped) = watch::channel(false);
        let (hub, writer) = hub_of(&store, stopped);
        let restoring = Instant::now();
        restore_hub_from_store(&store, &hub).await.unwrap();
        let restore_ms = restoring.elapsed().as_millis();
        let showing = Instant::now();
        let reports = Reports::new(Arc::clone(&self.host), SCOPE.to_owned(), hub.clone());
        reports.show_all().unwrap();
        let awaited = hub.awaited_actors();
        let there = awaited.iter().filter(|(_, there)| *there);
        hub.admit_left_out(there.clone().map(|(session, _)| session.as_str()));
        let start = Start {
            ms: clock.elapsed().as_millis(),
            restore_ms,
            actors_ms: showing.elapsed().as_millis(),
            with_actors: there.count(),
            unavailable: awaited.iter().filter(|(_, there)| !there).count(),
        };
        drop(reports);
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        stop.send_replace(true);
        drop(hub);
        writer.await.unwrap();
        start
    }

    /// Where the main Store is, if this test has made it.
    pub fn directory(&self) -> PathBuf {
        self.dir.path().to_owned()
    }

    async fn open(store: Store, dir: tempfile::TempDir) -> Self {
        let (stop, stopped) = watch::channel(false);
        let (hub, writer) = hub_of(&store, stopped);
        let (tx, left) = mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let host = open(&home).await.unwrap();
        let actor = SessionActor::new(host.cas().clone()).shown_in(hub.clone());
        let host = host.with_rust_actor(actor);
        host.ledger().install_core::<SessionTables>().unwrap();
        host.ledger().install_core::<TranscriptTables>().unwrap();
        Self {
            store,
            hub,
            host: Arc::new(host),
            router: RuntimeRouter::new(),
            left,
            stop,
            writer,
            ops: 0,
            dir,
            ledger_copy: None,
        }
    }

    pub async fn create(&self, id: &str, provider: &str) {
        self.hub.create_local_session(
            id.into(),
            provider.into(),
            "/tmp".into(),
            "a title".into(),
            SessionOrigin::Web,
            false,
        );
        self.hub.set_status(id, Status::Running, None);
        self.flushed().await;
    }

    async fn flushed(&self) {
        assert!(self.hub.store_barrier().unwrap().await.unwrap().unwrap());
    }

    async fn sql(&self, text: &str) {
        self.store.execute_for_test(text).await.unwrap();
    }

    async fn setting(&self, prefix: &str, value: &Value) {
        self.setting_of(S, prefix, value).await;
    }

    pub async fn setting_of(&self, session: &str, prefix: &str, value: &Value) {
        let value = value.to_string().replace('\'', "''");
        self.sql(&format!(
            "INSERT OR REPLACE INTO settings(key,value) VALUES('{prefix}{session}','{value}')"
        ))
        .await;
    }

    pub async fn forget_setting(&self, session: &str, prefix: &str) {
        self.sql(&format!(
            "DELETE FROM settings WHERE key='{prefix}{session}'"
        ))
        .await;
    }

    /// The same in the Store and in the Hub, as after a start.
    async fn seed(&self, seed: Seed) {
        let Seed {
            queue,
            drafts,
            settings,
            sent,
        } = seed;
        // As the Hub writes them.
        let (queue, drafts) = (rows_of(&queue), rows_of(&drafts));
        let text = |rows: &[QueuedMessage]| json!(rows).to_string().replace('\'', "''");
        self.sql(&format!(
            "UPDATE sessions SET queue='{}', drafts='{}' WHERE id='{S}'",
            text(&queue),
            text(&drafts)
        ))
        .await;
        self.setting("transcript_ledger:session:", &json!("moved"))
            .await;
        self.hub.keep_output_in_ledger(S);
        self.hub.learn_durable_output(S, []);
        for (prefix, value) in &settings {
            self.setting(prefix, value).await;
        }
        let mut dispatches = Vec::new();
        for (at, (cmid, retired)) in (1..).zip(sent) {
            self.sql(&format!(
                "INSERT INTO prompt_dispatches VALUES('{S}','{cmid}','{{\"kind\":\"owner\"}}',
                 '{{\"kind\":\"owner\"}}',{at},{},{at})",
                i64::from(retired)
            ))
            .await;
            dispatches.push(PromptDispatchRecord {
                session_id: S.into(),
                cmid: cmid.into(),
                origin: DeliveryOrigin::Owner,
                trigger: DeliveryOrigin::Owner,
                dispatched_at_ms: at,
                undelivered_retired: retired,
                dispatch_seq: at,
            });
        }
        let on = |prefix: &str| settings.contains(&(on_key(prefix), json!(true)));
        let back = Returning {
            queue,
            drafts,
            paused: on(keys::SESSION_QUEUE_PAUSED_PREFIX),
            settings,
            dispatches,
            ..Returning::default()
        };
        self.hub.returned_from_actor(S, back);
        self.flushed().await;
    }

    pub fn moves(&self) -> Moves<'_, Backend, Executor> {
        Moves {
            host: &self.host,
            scope: SCOPE,
            hub: &self.hub,
            store: &self.store,
            router: &self.router,
        }
    }

    /// Without the mark of the move, and without the time of the last change,
    /// which every write sets.
    pub async fn main_of(&self, session: &str) -> StoredSession {
        self.flushed().await;
        let stored = self.store.stored_session(session).await;
        let mut stored = stored.unwrap().unwrap();
        stored.columns.remove("updated_at_ms");
        stored.settings.remove(crate::session_import::MARK);
        stored
    }

    async fn main(&self) -> StoredSession {
        self.main_of(S).await
    }

    pub fn state_of(&self, session: &str) -> State {
        let actor = format!("session:{session}");
        load(self.host.actor_state(&actor, SCOPE).unwrap()).unwrap()
    }

    fn state(&self) -> State {
        self.state_of(S)
    }

    fn owned(&self) -> Option<u64> {
        let ledger = self.host.ledger();
        ledger.read(|db| rows::generation(db, S)).unwrap()
    }

    /// What work wants of the session.
    async fn ask(&mut self, command: ToSession) {
        let command = Command::Work {
            command,
            open: true,
            unread: false,
            context: Ctx::Open,
        };
        self.turn(command).await.unwrap();
    }

    async fn give(&mut self, rule: Rule, text: Option<&str>) -> Result<Option<Reply>> {
        let command = Command::Decide {
            rule,
            open: true,
            unread: false,
            context: Ctx::Open,
            text: text.map(|text| Text {
                text: text.into(),
                content: Vec::new(),
            }),
            request: None,
            again: false,
        };
        self.turn(command).await
    }

    async fn turn(&mut self, command: Command) -> Result<Option<Reply>> {
        self.ops += 1;
        let op = format!("session/{S}/test/{}", self.ops);
        let turn = Turn {
            component: Some("session"),
            input: serde_json::to_value(command)?,
            ..request(self.host.ledger().epoch(), "session:sess-1", &op, 0)
        };
        let reply = self.host.turn_reply(&turn, None).await?.reply;
        Ok(reply.map(serde_json::from_value).transpose()?)
    }

    /// A client gives this message to the actor. Whether it was a repeat.
    async fn repeats(&mut self, cmid: &str) -> bool {
        let new = New {
            id: format!("new-{cmid}"),
            cmid: Some(cmid.into()),
            kind: Kind::Prompt,
            text: Given::Given,
        };
        let rule = Rule::Submit {
            new,
            origin: Some(Origin::Owner),
            by: Origin::Owner,
            front: false,
            managed: false,
        };
        match self.give(rule, Some("again")).await.unwrap() {
            Some(Reply::Done { events, .. }) => {
                (events.iter()).any(|event| matches!(event, Event::Duplicate { .. }))
            }
            other => panic!("{other:?}"),
        }
    }

    fn submit(&self, cmid: &str) -> PromptAdmission {
        let cmid = Some(cmid.to_owned());
        (self.hub).submit(S, "again".into(), Vec::new(), cmid, &RequestCaller::Person)
    }

    /// The prompts that anybody has sent.
    pub fn sent(&mut self) -> usize {
        let hub = std::iter::from_fn(|| self.left.try_recv().ok()).count();
        let query = "SELECT count(*) FROM effects";
        let actors = self.host.ledger();
        let actors: usize = actors
            .read(|db| Ok(db.query_row(query, [], |row| row.get(0))?))
            .unwrap();
        hub + actors
    }

    fn nothing_left(&mut self) {
        assert_eq!(self.sent(), 0);
    }

    pub async fn end(self) {
        self.stop.send_replace(true);
        drop(self.hub);
        self.writer.await.unwrap();
    }
}

fn on_key(prefix: &str) -> &'static str {
    let known = [
        keys::SESSION_QUEUE_PAUSED_PREFIX,
        keys::SESSION_HIBERNATED_PREFIX,
        keys::SESSION_FAILURE_HOLD_PREFIX,
    ];
    known.into_iter().find(|known| *known == prefix).unwrap()
}

fn reasons(error: &anyhow::Error) -> Vec<&'static str> {
    let Some(stays) = error.downcast_ref::<Stays>() else {
        panic!("{error:#}");
    };
    stays.0.iter().map(Refusal::name).collect()
}

/// A paused session with something in every place that moves.
pub(super) fn full() -> Seed {
    let mut head = row("q1", Some("head"));
    head["explicit"] = json!({"command": "send-now"});
    let mut peer = row("q2", Some("from-a-peer"));
    peer["origin"] = json!({"kind": "peer", "from_session": "sess-2"});
    peer["initiator"] = json!(DeliveryOrigin::matrix("wakeup"));
    let mut later = draft("d1", Some("later"));
    later["schedule"] = json!({
        "fire_at_ms": DUE, "delivery": "front", "scheduled_by": {"kind": "owner"},
    });
    let mut overdue = draft("d2", Some("overdue"));
    overdue["schedule"] = json!({"fire_at_ms": 5, "delivery": "back"});
    let mut unsure = draft("recovery-q9", None);
    unsure["origin"] = Value::Null;
    let mut saved = draft("recovery-q8", Some("recovery-lost"));
    saved["content"] = json!([{"type": "text", "text": "x".repeat(10_000)}]);
    let mut old = row("q3", None);
    old["origin"] = Value::Null;
    old["initiator"] = Value::Null;
    Seed {
        queue: vec![head, peer, old],
        drafts: vec![later, overdue, unsure, saved, draft("d3", None)],
        settings: vec![
            (keys::SESSION_QUEUE_PAUSED_PREFIX, json!(true)),
            (
                keys::SESSION_RESOURCE_WAIT_PREFIX,
                json!({"reason": "no memory", "since_ms": 7, "retry_dispatch": "head"}),
            ),
            (
                keys::SESSION_HELD_SENDS_PREFIX,
                json!([{"cmid": "sent-now", "at_ms": super::super::queue::now_ms()}]),
            ),
            (keys::SESSION_REMOVED_PROMPTS_PREFIX, json!(["removed"])),
        ],
        sent: vec![("head", false), ("click", false), ("unsure", true)],
    }
}

const REPEATS: &[&str] = &[
    "head",
    "from-a-peer",
    "later",
    "overdue",
    "click",
    "unsure",
    "removed",
    "recovery-lost",
];

#[tokio::test]
async fn edge_view_follows_both_directions() {
    let desk = Desk::new(full()).await;
    crate::server::client_ws::edge_view::tests::round_trip(desk.moves(), S).await;
    desk.end().await;
}

#[tokio::test]
async fn a_session_goes_to_its_actor_and_back_without_a_change() {
    let mut desk = Desk::new(full()).await;
    let before = desk.main().await;
    let queue = desk.hub.queue_resync(S).map(|patch| json!(patch));
    for round in 1..=2 {
        desk.moves().to_actor(S).await.unwrap();
        assert_eq!(desk.owned(), Some(round));
        let state = desk.state();
        assert_eq!((state.queue.len(), state.drafts.len()), (3, 5));
        assert!(state.paused);
        let back = state.came_back.unwrap();
        assert_eq!((back.id.as_str(), back.passes), ("q1", true));
        assert_eq!(state.requests.held.as_deref(), Some("send-now"));
        let kinds: Vec<_> = state.drafts.iter().map(|draft| draft.kind).collect();
        let (plain, unsure) = (Kind::Prompt, Kind::Recovery);
        assert_eq!(kinds, [plain, plain, unsure, unsure, plain]);
        // Clients see the same rows, and the main Store keeps the old ones.
        let shown = desk.hub.queue_resync(S).map(|patch| json!(patch));
        let value = |patch: &Option<Value>| patch.as_ref().unwrap()["value"].clone();
        for list in ["queue", "drafts"] {
            assert_eq!(value(&shown)[list], value(&queue)[list], "{list}");
        }
        assert_eq!(desk.main().await, before);

        desk.moves().to_hub(S).await.unwrap();
        assert_eq!(desk.owned(), None);
        assert_eq!(desk.main().await, before);
        let shown = desk.hub.queue_resync(S).map(|patch| json!(patch));
        for list in ["queue", "drafts"] {
            assert_eq!(value(&shown)[list], value(&queue)[list], "{list}");
        }
        assert!(!desk.hub.is_actor_session(S));
    }
    desk.nothing_left();
    desk.end().await;
}

#[tokio::test]
async fn every_recorded_id_is_a_repeat_before_and_after_the_move_and_the_return() {
    let mut desk = Desk::new(full()).await;
    for cmid in REPEATS {
        assert_eq!(desk.submit(cmid), PromptAdmission::Duplicate, "{cmid}");
    }
    desk.moves().to_actor(S).await.unwrap();
    for cmid in REPEATS {
        assert!(desk.repeats(cmid).await, "{cmid} would be sent twice");
    }
    // One that only the actor got, and that a person removed there.
    assert!(!desk.repeats("actors-own").await);
    let id = "new-actors-own".to_owned();
    desk.give(Rule::RemoveQueued { id }, None).await.unwrap();
    desk.moves().to_hub(S).await.unwrap();
    for cmid in REPEATS.iter().chain(&["actors-own"]) {
        assert_eq!(desk.submit(cmid), PromptAdmission::Duplicate, "{cmid}");
    }
    assert!(matches!(
        desk.submit("really-new"),
        PromptAdmission::Accepted { .. }
    ));
    desk.nothing_left();
    desk.end().await;
}

/// The Hub stores null for a setting that it takes back, and nearly every real
/// session has some of these.
#[tokio::test]
async fn settings_that_were_taken_back_keep_a_session_on_neither_side() {
    let mut desk = Desk::new(full()).await;
    // Its own mark says that a session moves, and is no setting of the Hub.
    let of_the_hub =
        || (session_import::SETTINGS.iter()).filter(|(key, _)| *key != session_import::MARK);
    for (prefix, _) in of_the_hub() {
        desk.sql(&format!(
            "INSERT OR IGNORE INTO settings(key,value) VALUES('{prefix}{S}','null')"
        ))
        .await;
    }
    let before = desk.main().await;
    assert_eq!(before.settings.len(), of_the_hub().count());
    desk.moves().to_actor(S).await.unwrap();
    desk.moves().to_hub(S).await.unwrap();
    let after = desk.main().await;
    assert_eq!(after.settings, before.settings);
    let rows = |stored: &StoredSession| json!([stored.queue(), stored.drafts()]);
    assert_eq!(rows(&after), rows(&before));
    desk.nothing_left();
    desk.end().await;
}

/// After a restart the Hub waits for the echo of the last prompt, unless it is in
/// the end of the transcript that it has. The whole transcript knows better.
#[tokio::test]
async fn the_echo_of_the_last_prompt_is_looked_for_in_the_whole_transcript() {
    let seed = Seed {
        sent: vec![("last", false)],
        ..Seed::default()
    };
    let mut desk = Desk::new(seed).await;
    let leaving = desk.hub.session_leaving(S).unwrap();
    assert!(leaving.awaited.iter().eq(["last"]));
    let error = desk.moves().to_actor(S).await.unwrap_err();
    assert_eq!(reasons(&error), ["prompt_unconfirmed"]);
    assert_eq!(desk.owned(), None);

    let echo = |tx: &CoreTx<'_, TranscriptTables>| {
        tx.execute(
            "INSERT INTO core_transcript_sessions(session_id,next_seq,projection)
             VALUES(?,1,'{}')",
            [S],
        )?;
        tx.execute(
            "INSERT INTO core_transcript_rows(session_id,seq,event_kind,cmid,payload,
             created_at_ms,updated_at_ms) VALUES(?,0,'update','last','{}',1,1)",
            [S],
        )?;
        Ok(())
    };
    (desk.host.ledger().core(WriteClass::Command, echo).await).unwrap();
    desk.moves().to_actor(S).await.unwrap();
    assert!(desk.repeats("last").await, "it would be sent twice");
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(desk.submit("last"), PromptAdmission::Duplicate);
    desk.nothing_left();
    desk.end().await;
}

#[tokio::test]
async fn an_overdue_timer_says_that_it_is_late() {
    let desk = Desk::new(full()).await;
    desk.moves().to_actor(S).await.unwrap();
    let wakes = desk.host.ledger().read(|db| {
        let mut query = db.prepare("SELECT at_ms, payload FROM wakes ORDER BY at_ms")?;
        let wakes = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(wakes.collect::<Result<Vec<(i64, Vec<u8>)>, _>>()?)
    });
    let wakes: Vec<_> = (wakes.unwrap().into_iter())
        .map(|(at_ms, due)| (at_ms, serde_json::from_slice::<Value>(&due).unwrap()))
        .collect();
    assert_eq!(wakes.len(), 2);
    assert_eq!((wakes[0].0, &wakes[0].1["late"]), (5, &json!(true)));
    assert_eq!((wakes[1].0, &wakes[1].1["late"]), (DUE, &json!(false)));
    desk.end().await;
}

#[tokio::test]
async fn whatever_the_two_sides_say_differently_keeps_the_session_in_the_hub() {
    for (change, reason) in [
        ("UPDATE sessions SET title='another'", "title_differs"),
        ("UPDATE sessions SET queue='[]'", "queue_differs"),
        ("UPDATE sessions SET drafts='[]'", "drafts_differ"),
        (
            "UPDATE sessions SET config_preferences='{\"model\":\"m\"}'",
            "options_differ",
        ),
        (
            "UPDATE settings SET value='false' WHERE key='session_queue_paused:sess-1'",
            "pause_differs",
        ),
        (
            "INSERT INTO settings(key,value) VALUES('session_hibernated:sess-1','true')",
            "stop_differs",
        ),
        (
            "UPDATE settings SET value='[]' WHERE key='session_removed_prompts:sess-1'",
            "settings_differ",
        ),
    ] {
        let mut desk = Desk::new(full()).await;
        desk.sql(change).await;
        let before = desk.main().await;
        let error = desk.moves().to_actor(S).await.unwrap_err();
        assert!(reasons(&error).contains(&reason), "{reason}: {error}");
        assert_eq!(desk.owned(), None);
        assert!(!desk.hub.is_actor_session(S), "the fence is gone");
        assert_eq!(desk.main().await, before);
        desk.nothing_left();
        desk.end().await;
    }
}

#[tokio::test]
async fn a_worker_that_works_or_that_nobody_knows_keeps_the_session_in_the_hub() {
    let with = |change: Value| {
        let mut one = serde_json::to_value(worker(S, "running")).unwrap();
        let change = change.as_object().unwrap().clone();
        one.as_object_mut().unwrap().extend(change);
        vec![serde_json::from_value(one).unwrap()]
    };
    for (workers, reason) in [
        (Vec::new(), "worker_unknown"),
        (with(json!({"state": "busy"})), "worker_busy"),
        (with(json!({"state": "starting"})), "worker_busy"),
        (with(json!({"current_turn_id": "t"})), "worker_busy"),
        (with(json!({"pending_prompt_count": 1})), "worker_busy"),
        (
            with(json!({"last_runtime_seq": 3})),
            "worker_ahead_of_transcript",
        ),
    ] {
        let desk = Desk::new(full()).await;
        let runtime = RemoteRuntime::for_test(desk.hub.clone(), workers);
        desk.router.install("local".into(), runtime);
        let info = desk.hub.session_info(S).unwrap();
        let found = moves::worker_refusals(&desk.hub, &desk.router, &info.meta);
        let found: Vec<_> = found.iter().map(Refusal::name).collect();
        assert_eq!(found, [reason]);
        let error = desk.moves().to_actor(S).await.unwrap_err();
        assert!(!reasons(&error).is_empty());
        assert_eq!(desk.owned(), None);
        desk.end().await;
    }
}

/// A command that comes while the session is held is answered, and is in
/// neither of the two places.
#[tokio::test]
async fn a_command_during_a_move_that_fails_is_answered_and_stored_nowhere() {
    let mut desk = Desk::new(full()).await;
    let before = desk.main().await;
    let mut heard = desk.hub.subscribe();
    let fenced = desk.moves().fence(S).await.unwrap();
    assert!(!desk.submit("meanwhile").admitted());
    let answered = std::iter::from_fn(|| heard.try_recv().ok()).any(|frame| {
        let said = json!(frame.outbound());
        said["type"] == "command_result" && said["cmid"] == "meanwhile"
    });
    assert!(answered, "the client hears that it was not stored");
    // Its actor does not exist yet.
    let new = New {
        id: "x".into(),
        cmid: Some("meanwhile".into()),
        kind: Kind::Prompt,
        text: Given::Given,
    };
    let rule = Rule::Submit {
        new,
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        front: false,
        managed: false,
    };
    assert!(desk.give(rule, Some("x")).await.is_err());
    // Somebody changes the Store between the two looks.
    desk.sql("UPDATE sessions SET title='another'").await;
    let error = desk.moves().commit(S, &fenced, 1).await.unwrap_err();
    assert_eq!(reasons(&error), ["changed"]);
    assert!(!desk.moves().settle(S).unwrap());
    desk.sql("UPDATE sessions SET title='a title'").await;
    assert_eq!(desk.main().await, before);
    assert!(desk.submit("meanwhile").admitted());
    desk.nothing_left();
    desk.end().await;
}

#[tokio::test]
async fn an_unconfirmed_prompt_comes_back_as_a_draft_and_is_never_sent_again() {
    let mut desk = Desk::new(Seed::default()).await;
    desk.moves().to_actor(S).await.unwrap();
    assert!(!desk.repeats("uncertain").await);
    let error = desk.moves().to_hub(S).await.unwrap_err();
    assert_eq!(reasons(&error), ["prompt_in_flight"]);
    let epoch = desk.state().sent.unwrap().epoch;
    desk.give(Rule::Unconfirmed { epoch }, None).await.unwrap();
    assert!(!sought(S, 1, &desk.state().sent.unwrap()).is_empty());
    desk.moves().to_hub(S).await.unwrap();

    let stored = desk.main().await;
    assert!(stored.queue().unwrap().is_empty());
    let drafts = stored.drafts().unwrap();
    assert_eq!(drafts.len(), 1);
    assert!(drafts[0].id.starts_with("recovery-"));
    assert_eq!(
        (drafts[0].cmid.as_deref(), drafts[0].text.as_str()),
        (None, "again")
    );
    let known = stored.dispatches.iter().find(|one| one.cmid == "uncertain");
    assert!(known.unwrap().retired);
    assert_eq!(desk.submit("uncertain"), PromptAdmission::Duplicate);
    assert!(desk.left.try_recv().is_err(), "nothing is sent");
    desk.end().await;
}

/// Every step can be the last one of a process.
#[tokio::test]
async fn a_return_that_stops_half_way_leaves_the_actor_with_the_session() {
    let mut desk = Desk::new(full()).await;
    desk.moves().to_actor(S).await.unwrap();
    let (state, _) = desk.moves().export(S).await.unwrap();
    assert_eq!(desk.owned(), Some(1));
    // The actor goes on, and the export is out of date.
    assert!(!desk.repeats("after-the-export").await);
    let error = desk.moves().hand_over(S, &state).await.unwrap_err();
    assert!(error.to_string().contains("changed since"), "{error:#}");
    assert_eq!(desk.owned(), Some(1));
    assert_eq!(desk.state().queue.len(), 4);
    // The next try writes everything again.
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(desk.main().await.queue().unwrap().len(), 4);
    assert_eq!(desk.submit("after-the-export"), PromptAdmission::Duplicate);
    // Whatever the actor hears now, it refuses.
    let late = desk.give(Rule::Pause { on: false }, None).await;
    assert!(late.is_err());
    assert_eq!(
        desk.state(),
        State::new(state.identity, RuleStatus::Running)
    );
    desk.nothing_left();
    desk.end().await;
}

/// A turn that runs keeps the session at its actor, and its end lets it go.
#[tokio::test]
async fn a_session_with_a_running_turn_stays_until_that_is_over() {
    let mut desk = Desk::new(Seed::default()).await;
    desk.moves().to_actor(S).await.unwrap();
    assert!(!desk.repeats("running").await);
    let epoch = desk.state().sent.unwrap().epoch;
    let delivered = Rule::Delivered {
        epoch,
        from_seq: None,
    };
    desk.give(delivered, None).await.unwrap();
    let turn = "turn-1".to_owned();
    let started = Rule::TurnStarted { turn: turn.clone() };
    desk.give(started, None).await.unwrap();
    let error = desk.moves().to_hub(S).await.unwrap_err();
    assert!(reasons(&error).contains(&"turn"), "{error:?}");
    assert_eq!(desk.owned(), Some(1));
    let (turn, normal) = (Some(turn), true);
    desk.give(Rule::TurnEnded { turn, normal }, None)
        .await
        .unwrap();
    let error = desk.moves().to_hub(S).await.unwrap_err();
    assert_eq!(reasons(&error), ["prompt_in_flight"], "nobody has shown it");
    let (cmid, origin) = (desk.state().sent.unwrap().item.id, None);
    desk.give(Rule::Shown { cmid, origin }, None).await.unwrap();
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(desk.owned(), None);
    assert_eq!(desk.sent(), 1, "only the prompt that ran");
    desk.end().await;
}

/// The Hub sends no notice of an actor. One that waits would be neither told nor
/// taken back there, and the purge of its session would wait for ever.
#[tokio::test]
async fn a_session_with_a_waiting_notice_stays_until_that_is_taken_back() {
    let mut desk = Desk::new(full()).await;
    desk.moves().to_actor(S).await.unwrap();
    let tell = ToSession::Tell {
        notice: "a-notice".into(),
        text: "it is done".into(),
        source: NoticeSource::ManagedCall,
        clear_generation: None,
        ends: None,
    };
    desk.ask(tell).await;
    assert_eq!(desk.state().notices.len(), 1);
    let error = desk.moves().to_hub(S).await.unwrap_err();
    assert_eq!(reasons(&error), ["notice"]);
    assert_eq!(desk.owned(), Some(1));
    let untell = ToSession::Untell {
        notice: "a-notice".into(),
    };
    desk.ask(untell).await;
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(desk.owned(), None);
    desk.nothing_left();
    desk.end().await;
}

#[tokio::test]
async fn what_the_actor_changed_comes_back() {
    let mut desk = Desk::new(full()).await;
    desk.moves().to_actor(S).await.unwrap();
    let title = "a new title".to_owned();
    desk.give(Rule::Rename { title, only: None }, None)
        .await
        .unwrap();
    let option = Rule::Configure {
        selection: Selection {
            id: "model".to_owned(),
            value: json!("another"),
            reserved: false,
            billable: false,
            by_owner: true,
        },
        marks: serde_json::Map::new(),
        needs_idle: false,
    };
    desk.give(option, None).await.unwrap();
    desk.give(Rule::RemoveQueued { id: "q1".into() }, None)
        .await
        .unwrap();
    desk.give(Rule::RemoveDraft { id: "d2".into() }, None)
        .await
        .unwrap();
    desk.moves().to_hub(S).await.unwrap();
    let stored = desk.main().await;
    assert_eq!(stored.columns["title"], "a new title");
    // The row of the agent has the option too.
    let options = "SELECT config_preferences FROM session_agents
         WHERE session_id='sess-1' AND state='active'";
    let options: Value = serde_json::from_str(&desk.store.texts(options).await[0]).unwrap();
    assert_eq!(options["model"], "another");
    let ids = |rows: Option<Vec<QueuedMessage>>| -> Vec<_> {
        rows.unwrap().into_iter().map(|row| row.id).collect()
    };
    assert_eq!(ids(stored.queue()), ["q2", "q3"]);
    assert_eq!(
        ids(stored.drafts()),
        ["d1", "recovery-q9", "recovery-q8", "d3"]
    );
    // The head that waited is gone, and its command has ended.
    assert!(stored.settings[keys::SESSION_RESOURCE_WAIT_PREFIX].is_null());
    let receipts = stored.settings[keys::SESSION_HELD_SENDS_PREFIX].to_string();
    assert!(receipts.contains("send-now") && receipts.contains("sent-now"));
    assert_eq!(desk.hub.held_send_replay(S, "send-now"), Some(false));
    let info = desk.hub.session_info(S).unwrap();
    assert_eq!(info.meta.title, "a new title");
    for cmid in ["head", "overdue"] {
        assert_eq!(desk.submit(cmid), PromptAdmission::Duplicate, "{cmid}");
    }
    desk.nothing_left();
    desk.end().await;
}

/// A person has to answer first. The move says so, and it changes nothing about the
/// approval; one that comes during the export stops the last step too.
#[tokio::test]
async fn a_session_with_a_pending_approval_stays_on_either_side() {
    let mut desk = Desk::new(full()).await;
    let ask = |id: &str| NewApproval {
        approval_id: id.into(),
        parent_session_id: S.into(),
        request_id: id.into(),
        scope_kind: ApprovalScopeKind::Preset,
        scope_value: "astra-max".into(),
        request_fingerprint: "fp".into(),
        agent: "codex".into(),
        purpose_json: "\"review\"".into(),
        summary: "check".into(),
        reason: "preset_approval_required".into(),
        preset: Some("astra-max".into()),
        deferred_call_json: Some("{}".into()),
        expires_at_ms: DUE,
        now_ms: 1,
    };
    let answered = async |store: &Store, id: &str| {
        let decline = ApprovalDecisionInput {
            approval_id: id.into(),
            decision: ApprovalDecision::Decline,
            decline_notice: Some(ApprovalNoticeInput {
                notice_text: "declined".into(),
                clear_generation: 0,
            }),
        };
        let done = store.decide_approval_batch(S, &[decline], 1, 2).await;
        done.unwrap();
        store
            .execute_for_test("DELETE FROM approval_notices")
            .await
            .unwrap();
    };
    let store = desk.store.clone();
    let waiting = async |id: &str| {
        let row = store.managed_call_approval(S, id).await.unwrap().unwrap();
        row.state == ApprovalState::Waiting
    };

    store
        .record_pending_approval(&ask("apr-in-the-hub"))
        .await
        .unwrap();
    let error = desk.moves().to_actor(S).await.unwrap_err();
    assert!(
        format!("{error:#}").contains("pending_approval"),
        "{error:#}"
    );
    assert!(waiting("apr-in-the-hub").await);
    answered(&store, "apr-in-the-hub").await;
    desk.moves().to_actor(S).await.unwrap();

    let asked = store
        .record_approval_of_actor(&ask("apr-of-the-actor"))
        .await;
    assert!(matches!(
        asked.unwrap(),
        RecordApprovalOutcome::Recorded { .. }
    ));
    let error = desk.moves().to_hub(S).await.unwrap_err();
    assert_eq!(reasons(&error), ["pending_approval"]);
    assert!(waiting("apr-of-the-actor").await);
    answered(&store, "apr-of-the-actor").await;

    let (state, _) = desk.moves().export(S).await.unwrap();
    let asked = store.record_approval_of_actor(&ask("apr-too-late")).await;
    assert!(matches!(
        asked.unwrap(),
        RecordApprovalOutcome::Recorded { .. }
    ));
    let error = desk.moves().hand_over(S, &state).await.unwrap_err();
    assert_eq!(reasons(&error), ["pending_approval"]);
    assert_eq!(desk.owned(), Some(1));
    assert!(waiting("apr-too-late").await);
    answered(&store, "apr-too-late").await;
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(desk.owned(), None);
    desk.nothing_left();
    desk.end().await;
}

#[tokio::test]
async fn trigger_actor_handoff_preserves_explicit_intent_and_fences_old_copies() {
    use crate::server::superagent::sessions::{Member, Sessions};

    let desk = Desk::new(full()).await;
    let sessions = Sessions {
        host: desk.host.as_ref(),
        scope: SCOPE,
    };
    let meta = desk.hub.session_info(S).unwrap().meta;
    let read = |snapshot: &StoredSession| {
        let member = Member::from_store(&meta, snapshot, desk.hub.actor_facts(S))?;
        sessions.read(member)
    };
    let copy = || desk.store.stored_session(S);
    let before = copy().await.unwrap().unwrap();
    assert!(read(&before).is_err());
    desk.moves().to_actor(S).await.unwrap();
    let first = copy().await.unwrap().unwrap();
    let key = crate::core::session_triggers::retained_key().unwrap();
    let [retained] = desk.hub.retained_settings(S, [key]);
    assert_eq!(first.settings.get(key.prefix()), retained.as_ref());
    assert!(read(&before).is_err());
    let head = read(&first).unwrap().head().unwrap();
    assert!(head.requested);
    assert_eq!(head.row, "q1");
    desk.moves().to_hub(S).await.unwrap();
    assert!(read(&first).is_err());
    assert!(desk.main().await.queue().unwrap()[0].explicit.is_some());
    desk.moves().to_actor(S).await.unwrap();
    assert!(read(&first).is_err());
    let second = copy().await.unwrap().unwrap();
    assert_eq!(read(&second).unwrap().head().unwrap(), head);
    desk.end().await;
}
