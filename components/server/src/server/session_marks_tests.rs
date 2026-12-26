//! The real start of the Controller with sessions that an actor has. Their rows
//! in the main Store are old, so no start may read or change them.
use std::{
    os::unix::process::ExitStatusExt as _,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use matrix_server_runtime::{
    actor_ledger::{Connection, CoreTx, HomeWriter, Ledger, RecoveryEvidence, Startup, WriteClass},
    session_rows::{self, SessionTables},
};
use serde_json::json;
use tokio::sync::mpsc;

use super::*;
use crate::core::{DispatchReq, QueuedMessage};
use crate::prompt_origin::{DeliveryOrigin, RequestCaller};
use crate::store::preferences::faults::{self, KILL_AT};
use crate::{core_security::ControllerLock, plugin_dir::PluginDir, serve_args::ServeArgs};

/// The session that moves.
const S: &str = "sess-moves";
/// One for each start that shows that the others work.
const OTHERS: [&str; 5] = ["sess-a", "sess-b", "sess-c", "sess-d", "sess-e"];
const MARK: &str = "session_ledger:session:sess-moves";
const DIR: &str = "MATRIX_TEST_SESSION_MARKS_DIR";
const WAY: &str = "MATRIX_TEST_SESSION_MARKS_WAY";
const REMINDER: &str = "session-notice:late:r1";
const SETTLED: &str = "session-notice:done";
const PERSON: &str = "from-a-person";

struct Running {
    hub: Hub,
    store: crate::store::Store,
    lifetime: PersistenceLifetime,
    dispatched: mpsc::Receiver<DispatchReq>,
    scheduler: tokio::task::JoinHandle<()>,
}

fn state(dir: &Path) -> PathBuf {
    dir.join("state")
}

/// The record of the host. Most tests have none.
fn floor(dir: &Path) -> PathBuf {
    dir.join("floor.json")
}

fn set_floor(dir: &Path, reader: u32) {
    let record = json!({"schema": 1, "readerSchema": reader});
    std::fs::write(floor(dir), record.to_string()).unwrap();
}

fn main_db(dir: &Path) -> Connection {
    let db = Connection::open(dir.join("main.sqlite")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db
}

async fn try_start(dir: &Path) -> anyhow::Result<Running> {
    start_with(dir, false).await
}

/// `actors`: as a release that runs the actors of sessions.
async fn start_with(dir: &Path, actors: bool) -> anyhow::Result<Running> {
    let mut args = ServeArgs::test_plugin_check(&dir.join("data"));
    let config = dir.join("home.json");
    std::fs::write(&config, json!({"state_dir": state(dir)}).to_string())?;
    std::fs::create_dir_all(state(dir))?;
    std::fs::create_dir_all(&args.data_dir)?;
    args.home_admission_config = Some(config);
    args.ledger_reader_floor = Some(floor(dir));
    let main = dir.join("main.sqlite");
    args.database_url = Some(format!("sqlite://{}?mode=rwc", main.display()));
    let plugins = PluginDir::open(&args.data_dir)?;
    let mut lifetime = PersistenceLifetime::default();
    lifetime.set_session_actors(actors);
    lifetime.install_lock(ControllerLock::acquire(&plugins)?);
    let identity = crate::service_identity::load_or_create(&args.data_dir)?;
    let auth = provider_accounts::retirement::open_provider_auth(&args.data_dir)?;
    let health = Arc::new(RuntimeHealth::default());
    let opened = open_persistence(
        &args,
        None,
        &plugins,
        (identity.as_str(), &auth),
        None,
        &health,
        &mut lifetime,
    );
    let opened = match Box::pin(opened).await {
        Ok(opened) => opened,
        Err(error) => return Err(lifetime.finish(Err(error)).await.unwrap_err()),
    };
    let (hub, store) = (opened.hub, opened.store.unwrap());
    let (tx, dispatched) = mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    let scheduler = start_scheduler(&hub, Some(&store), &health).await;
    Ok(Running {
        hub,
        store,
        lifetime,
        dispatched,
        scheduler,
    })
}

async fn start(dir: &Path) -> Running {
    try_start(dir).await.unwrap()
}

impl Running {
    async fn stop(mut self) {
        let written = self.hub.store_barrier().unwrap();
        assert!(written.await.unwrap().unwrap());
        self.scheduler.abort();
        self.lifetime.finish(Ok(())).await.unwrap();
    }

    /// Why a client sees `S` as unavailable.
    fn reason(&self) -> Option<String> {
        let rows = self.hub.session_list_for_client(|_| true);
        let row = rows.into_iter().find(|row| row.id == S);
        row.expect("the session is shown").history_unavailable
    }

    /// The Hub has no copy of `S`, nothing leaves for it, and `other` works.
    async fn left_out(&mut self, other: &str) -> String {
        let hub = &self.hub;
        assert!(hub.session_info(S).is_none());
        assert!(hub.is_left_out(S));
        assert!(hub.session_list().iter().all(|row| row.id != S));
        let send = |id: &str| {
            let cmid = Some(format!("to-{id}"));
            let person = RequestCaller::Person;
            hub.submit(id, "text".to_owned(), Vec::new(), cmid, &person);
        };
        send(S);
        assert!(hub.ensure_resident(other, "test").await.unwrap());
        send(other);
        let next = tokio::time::timeout(Duration::from_secs(10), self.dispatched.recv());
        assert_eq!(next.await.unwrap().unwrap().session_id, other);
        // The wakeup of `S` is overdue.
        let next = tokio::time::timeout(Duration::from_millis(300), self.dispatched.recv());
        assert!(next.await.is_err(), "nothing else leaves");
        self.reason().expect("the client sees a reason")
    }
}

/// Every row of the main Store that names the session, but not its mark. The
/// backfill of the cache facts only keeps its place there: the last session that
/// it looked at.
fn rows_of(dir: &Path) -> Vec<String> {
    let db = main_db(dir);
    let texts = |query: &str| -> Vec<String> {
        let mut query = db.prepare(query).unwrap();
        let rows = query.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    let mut found = Vec::new();
    for table in texts(
        "SELECT name FROM sqlite_schema WHERE type='table' \
         AND name<>'turn_cache_backfill_state' ORDER BY name",
    ) {
        let columns = texts(&format!("SELECT name FROM pragma_table_info('{table}')"));
        let columns: Vec<_> = (columns.iter())
            .map(|name| format!("quote(\"{name}\")"))
            .collect();
        let row = columns.join("||'|'||");
        found.extend(
            texts(&format!("SELECT {row} FROM \"{table}\" ORDER BY 1"))
                .into_iter()
                .filter(|row| row.contains(S) && !row.contains(MARK))
                .map(|row| format!("{table}: {row}")),
        );
    }
    found
}

/// The queue of a session that the Hub has, without what its wakeup adds.
fn queue(running: &Running, dir: &Path) -> Vec<String> {
    assert!(running.hub.session_info(S).is_some());
    assert!(!running.hub.is_left_out(S));
    let query = "SELECT queue FROM sessions WHERE id=?";
    let queue: String = main_db(dir)
        .query_row(query, [S], |row| row.get(0))
        .unwrap();
    let queue: Vec<QueuedMessage> = serde_json::from_str(&queue).unwrap();
    let cmids = queue.into_iter().filter_map(|row| row.cmid);
    cmids.filter(|cmid| !cmid.starts_with("__wake__")).collect()
}

fn mark(dir: &Path) -> Option<serde_json::Value> {
    let db = main_db(dir);
    let query = "SELECT (SELECT value FROM settings WHERE key=?)";
    let mark: Option<String> = db.query_row(query, [MARK], |row| row.get(0)).unwrap();
    mark.map(|mark| serde_json::from_str(&mark).unwrap())
}

fn mark_state(dir: &Path) -> Option<String> {
    Some(mark(dir)?["state"].as_str().unwrap().to_owned())
}

fn set_mark(dir: &Path, mark: Option<&str>) {
    let db = main_db(dir);
    db.execute("DELETE FROM settings WHERE key=?", [MARK])
        .unwrap();
    if let Some(mark) = mark {
        db.execute("INSERT INTO settings(key,value) VALUES(?,?)", [MARK, mark])
            .unwrap();
    }
}

/// The work of a session as it is while the Controller runs. A restart withdraws
/// the reminder and the settled notice from the queue of a Hub's session.
async fn seed(running: &Running, dir: &Path) {
    let store = &running.store;
    for id in [S].into_iter().chain(OTHERS) {
        let mut meta = crate::store::fixtures::session(id);
        meta.status = crate::core::Status::Exited;
        store.insert_session(&meta).await.unwrap();
    }
    store.upsert_wakeup(S, 1, "wake up").await.unwrap();
    let notice = Some(DeliveryOrigin::cowboy("session_notice"));
    let queue: Vec<QueuedMessage> = [(REMINDER, true), (SETTLED, true), (PERSON, false)]
        .into_iter()
        .map(|(cmid, automatic)| QueuedMessage {
            id: format!("row-{cmid}"),
            text: cmid.to_owned(),
            cmid: Some(cmid.to_owned()),
            origin: notice.clone().filter(|_| automatic),
            ..serde_json::from_value(json!({"id": ""})).unwrap()
        })
        .collect();
    let db = main_db(dir);
    db.execute(
        "UPDATE sessions SET queue=? WHERE id=?",
        [&serde_json::to_string(&queue).unwrap(), S],
    )
    .unwrap();
    db.execute(
        "INSERT INTO peer_notices(completion_id,parent_session_id,notice_kind,state,notice_text,
             created_at_ms,updated_at_ms) VALUES(?,?,'single','consumed','text',1,1)",
        [SETTLED, S],
    )
    .unwrap();
}

/// An earlier handle closes the ledger on its own thread.
async fn ledger(dir: &Path) -> Ledger {
    std::fs::create_dir_all(state(dir)).unwrap();
    for _ in 0..100 {
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        if let Ok(writer) = HomeWriter::open(&state(dir), 10, 1024, Startup::Live, evidence) {
            let ledger = Ledger::start(writer);
            ledger.install_core::<SessionTables>().unwrap();
            return ledger;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the ledger is still open");
}

async fn commit(
    ledger: &Ledger,
    write: impl FnOnce(&CoreTx<'_, SessionTables>) -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<()> {
    ledger
        .core::<SessionTables, _>(WriteClass::Control, move |tx| {
            write(tx)?;
            faults::hit("inside the ledger commit")
        })
        .await
}

async fn take(store: &crate::store::Store, ledger: &Ledger) -> anyhow::Result<()> {
    let import = |_| commit(ledger, |tx| session_rows::take(tx, S));
    store.move_session(ledger, S, import).await
}

/// What the Store says to a new command of `S`: nothing, or why not.
async fn command(store: &crate::store::Store, id: &str) -> Option<&'static str> {
    use crate::store::background_commands::{
        AdmitBackgroundCommand, AdmitBackgroundCommandOutcome as Outcome,
    };
    let new = AdmitBackgroundCommand {
        command_id: id.into(),
        session_id: S.into(),
        owner_user_id: "owner".into(),
        provider_account_id: String::new(),
        target_machine_id: "host-a".into(),
        operation_id: id.into(),
        args_hash: "h".into(),
        expected_clear_generation: None,
        command_preview: "run".into(),
        cwd: "/tmp".into(),
        deadline_ms: 100,
        now_ms: 1,
    };
    match store.admit_background_command(new).await.unwrap() {
        Outcome::Admitted(_) => None,
        Outcome::Refused { code, .. } => Some(code),
        Outcome::Replayed(_) => panic!("{id} is new"),
    }
}

/// Whatever mark is there. A move reads the open work after its mark, so it sees
/// what came before, and nothing comes behind it.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_begins_no_work_from_its_mark_until_it_is_back() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let running = start(dir).await;
    seed(&running, dir).await;
    let (store, ledger) = (&running.store, ledger(dir).await);
    let left = Some("session_has_moved");
    let import = |_| async {
        assert_eq!(mark_state(dir).as_deref(), Some("moving"));
        assert_eq!(command(store, "moving").await, left);
        commit(&ledger, |tx| session_rows::take(tx, S)).await
    };
    store.move_session(&ledger, S, import).await.unwrap();
    assert_eq!(mark_state(dir).as_deref(), Some("moved"));
    assert_eq!(command(store, "moved").await, left);
    let moved = mark(dir).unwrap().to_string();
    set_mark(dir, Some(r#"{"state":"held","reason":"a test"}"#));
    assert_eq!(command(store, "held").await, left);
    set_mark(dir, Some(&moved));
    give_back(store, &ledger, dir).await.unwrap();
    assert_eq!(mark(dir), None);
    assert_eq!(command(store, "back").await, None);
    drop(ledger);
    running.stop().await;
}

/// `S` goes back with a queue that the main Store never saw.
async fn give_back(store: &crate::store::Store, ledger: &Ledger, dir: &Path) -> anyhow::Result<()> {
    let export = async {
        let queue = json!([{"id": "new", "text": "new", "cmid": "from-the-actor"}]);
        let (mut db, queue) = (main_db(dir), queue.to_string());
        let tx = db.transaction()?;
        let write =
            |db: &Connection| db.execute("UPDATE sessions SET queue=? WHERE id=?", [&queue, S]);
        // Another value than an export before this one wrote.
        let other = "UPDATE sessions SET queue='[]' WHERE id=?";
        let refused = tx.execute(other, [S]).unwrap_err().to_string();
        assert!(refused.contains("has left the main Store"), "{refused}");
        let query = "DELETE FROM settings WHERE key=? RETURNING value";
        let mark: String = tx.query_row(query, [MARK], |row| row.get(0))?;
        assert_eq!(write(&tx)?, 1);
        tx.execute("INSERT INTO settings(key,value) VALUES(?,?)", [MARK, &mark])?;
        tx.commit()?;
        Ok(())
    };
    let back = commit(ledger, |tx| {
        let query = "UPDATE core_session_owners SET owner='hub' WHERE session_id=?";
        anyhow::ensure!(tx.execute(query, [S])? == 1);
        Ok(())
    });
    store.return_session(ledger, S, export, back).await
}

/// A Controller that gave `S` to its actor and stopped.
async fn imported(dir: &Path) {
    let running = start(dir).await;
    seed(&running, dir).await;
    let ledger = ledger(dir).await;
    take(&running.store, &ledger).await.unwrap();
    drop(ledger);
    running.stop().await;
    assert_eq!(mark(dir), Some(json!({"state": "moved", "generation": 1})));
}

fn hide(dir: &Path) {
    std::fs::rename(state(dir), dir.join("hidden")).unwrap();
}

fn bring_back(dir: &Path) {
    let _ = std::fs::remove_dir_all(state(dir));
    std::fs::rename(dir.join("hidden"), state(dir)).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_moved_session_stays_with_its_actor_until_it_goes_back() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    imported(dir).await;
    let old = rows_of(dir);
    let text = old.join("\n");
    for part in [REMINDER, SETTLED, PERSON, "scheduled_wakeups"] {
        assert!(text.contains(part), "{part}");
    }
    for other in &OTHERS[..2] {
        let mut running = start(dir).await;
        running.left_out(other).await;
        assert_eq!(running.hub.actor_may_act(S), Ok(()));
        running.stop().await;
        assert_eq!(rows_of(dir), old, "{other}");
        assert_eq!(mark_state(dir).as_deref(), Some("moved"));
    }

    let mut running = start(dir).await;
    let ledger = ledger(dir).await;
    give_back(&running.store, &ledger, dir).await.unwrap();
    running.left_out(OTHERS[2]).await;
    running.stop().await;
    assert_eq!(mark(dir), None);
    let running = start(dir).await;
    assert_eq!(queue(&running, dir), ["from-the-actor"]);
    assert_eq!(running.reason(), None);
    assert!(running.hub.actor_may_act(S).is_err());

    // The next move has the next number.
    take(&running.store, &ledger).await.unwrap();
    assert!(take(&running.store, &ledger).await.is_err());
    running.stop().await;
    assert_eq!(mark(dir), Some(json!({"state": "moved", "generation": 2})));
    let mut running = start(dir).await;
    running.left_out(OTHERS[3]).await;
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_of_the_hub_is_restored_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let running = start(dir).await;
    seed(&running, dir).await;
    running.stop().await;
    let old = rows_of(dir);
    let running = start(dir).await;
    // This is what must not happen to a session that moved.
    assert_eq!(queue(&running, dir), [PERSON]);
    running.stop().await;
    assert_ne!(rows_of(dir), old);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_ledger_only_the_moved_session_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    imported(dir).await;
    let old = rows_of(dir);
    let moved = mark(dir);
    hide(dir);
    // No release that moves sessions has run on this host.
    set_floor(dir, matrix_server_runtime::ledger_format::SESSIONS - 1);
    for (broken, actors, other) in [
        (false, false, OTHERS[0]),
        (false, true, OTHERS[1]),
        (true, false, OTHERS[3]),
        (true, true, OTHERS[4]),
    ] {
        if broken {
            std::fs::write(state(dir).join("home.sqlite3"), "no database").unwrap();
        }
        let mut running = start_with(dir, actors).await.unwrap();
        let reason = running.left_out(other).await;
        assert!(reason.contains("ledger"), "{reason}");
        assert!(running.hub.actor_may_act(S).is_err());
        running.stop().await;
        assert_eq!(rows_of(dir), old, "{reason}");
        assert_eq!(mark(dir), moved);
    }
    bring_back(dir);
    let mut running = start(dir).await;
    running.left_out(OTHERS[2]).await;
    assert_eq!(running.hub.actor_may_act(S), Ok(()));
    running.stop().await;
    assert_eq!(rows_of(dir), old);
}

/// A backup can have the marks of some sessions and not of those that moved after
/// it. So a mark is no sign that the others are the Hub's.
#[tokio::test(flavor = "multi_thread")]
async fn without_the_ledger_a_mark_does_not_free_the_other_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    imported(dir).await;
    let (old, moved) = (rows_of(dir), mark(dir));
    hide(dir);
    set_floor(dir, matrix_server_runtime::ledger_format::SESSIONS);
    for (broken, actors) in [(false, false), (false, true), (true, false), (true, true)] {
        if broken {
            std::fs::write(state(dir).join("home.sqlite3"), "no database").unwrap();
        }
        let mut running = start_with(dir, actors).await.unwrap();
        running.held_beside(S).await;
        let shown = running.store.show_hold().await.unwrap();
        assert_eq!(shown["hub"]["marked_as_moved"], 1, "{shown}");
        running.stop().await;
        assert_eq!(rows_of(dir), old, "{broken} {actors}");
        assert_eq!(mark(dir), moved);
    }

    // The ledger is back, and with it every session.
    bring_back(dir);
    let mut running = start(dir).await;
    assert_eq!(setting(dir, "session_ledger:hold"), None);
    running.left_out(OTHERS[2]).await;
    assert_eq!(running.hub.actor_may_act(S), Ok(()));
    running.stop().await;

    // A person may free the others, but never the one with a mark.
    hide(dir);
    let running = start(dir).await;
    running
        .store
        .release_every_session(&person())
        .await
        .unwrap();
    running.stop().await;
    let mut running = start(dir).await;
    running.left_out(OTHERS[0]).await;
    assert!(running.hub.actor_may_act(S).is_err());
    running.stop().await;

    // That was about this accident only.
    bring_back(dir);
    start(dir).await.stop().await;
    hide(dir);
    let mut running = start(dir).await;
    running.held_beside(S).await;
    running.stop().await;
}

/// A start tells who has the session, or holds it where a person sees it.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_settles_what_the_two_databases_say() {
    let moving = r#"{"state":"moving","generation":1}"#;
    let moved = r#"{"state":"moved","generation":1}"#;
    let hub = Some("hub");
    let actor = Some("actor");
    // Mark, owner and generation in the ledger; then the mark after the start,
    // and whether the actor may act. No mark: the Hub has the session.
    let cases = [
        (Some(moving), None, None, false),
        (Some(moving), hub, None, false),
        (Some(moving), actor, Some("moved"), true),
        (Some(moved), None, Some("moved"), false),
        (Some(moved), hub, Some("moved"), false),
        (None, actor, Some("held"), false),
        (Some(moved), Some("actor 2"), Some("moved"), false),
        (Some(moving), Some("actor 2"), Some("moving"), false),
    ];
    for (before, owner, after, acts) in cases {
        let case = format!("{before:?} {owner:?}");
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let running = start(dir).await;
        seed(&running, dir).await;
        running.stop().await;
        set_mark(dir, before);
        let ledger = ledger(dir).await;
        if let Some(owner) = owner {
            let (owner, generation) = match owner.split_once(' ') {
                Some((owner, _)) => (owner, 2),
                None => (owner, 1),
            };
            let write = commit(&ledger, move |tx| {
                let query = "INSERT INTO core_session_owners VALUES(?,?,?)";
                tx.execute(query, (S, owner, generation))?;
                Ok(())
            });
            write.await.unwrap();
        }
        drop(ledger);
        let old = rows_of(dir);
        let mut running = start(dir).await;
        assert_eq!(mark_state(dir).as_deref(), after, "{case}");
        assert_eq!(running.hub.actor_may_act(S).is_ok(), acts, "{case}");
        if after.is_none() {
            assert_eq!(queue(&running, dir), [PERSON], "{case}");
            assert_eq!(running.reason(), None, "{case}");
            running.stop().await;
            continue;
        }
        running.left_out(OTHERS[0]).await;
        running.stop().await;
        assert_eq!(rows_of(dir), old, "{case}");

        // Also when the next start cannot read the ledger.
        hide(dir);
        let mut running = start(dir).await;
        running.left_out(OTHERS[1]).await;
        running.stop().await;
        assert_eq!(rows_of(dir), old, "{case}");
        assert_eq!(mark_state(dir).as_deref(), after, "{case}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_unreadable_mark_stops_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    imported(dir).await;
    let old = rows_of(dir);
    set_mark(dir, Some(r#""moved""#));
    let error = try_start(dir).await.err().expect("the start fails");
    assert!(format!("{error:#}").contains(S), "{error:#}");
    assert_eq!(rows_of(dir), old);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_move_leaves_one_owner() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let running = start(dir).await;
    seed(&running, dir).await;
    let ledger = ledger(dir).await;
    let store = &running.store;
    for point in ["after the session mark", "inside the ledger commit"] {
        let import = |_| async {
            faults::hit(point)?;
            commit(&ledger, |tx| session_rows::take(tx, S)).await
        };
        let failed = faults::failing_at(point, store.move_session(&ledger, S, import));
        assert!(failed.await.is_err(), "{point}");
        assert_eq!(mark(dir), None, "{point}");
    }
    // An actor that does not take the session leaves it with the Hub.
    let nothing = store.move_session(&ledger, S, |_| async { Ok(()) });
    assert!(nothing.await.is_err());
    assert_eq!(mark(dir), None);
    // An uninstall of its plugin has begun: it deletes the row here and tells no actor.
    let begun = "INSERT INTO plugin_uninstall_operations(operation_id,service_id,machine_id,\
        plugin_id,intent,intent_sha256,phase,created_at_ms,updated_at_ms) \
        SELECT 'gone','service-test',machine_id,provider,'{}','','prepared',1,1 \
        FROM sessions WHERE id=?";
    main_db(dir).execute(begun, [S]).unwrap();
    let refused = take(store, &ledger).await.unwrap_err();
    assert!(refused.to_string().contains("uninstalled"), "{refused:#}");
    assert_eq!(mark(dir), None);
    let over = "UPDATE plugin_uninstall_operations SET phase='aborted'";
    main_db(dir).execute(over, []).unwrap();
    // The commit is done, so the move is, whatever happened after it.
    let point = "after the session commit";
    faults::failing_at(point, take(store, &ledger))
        .await
        .unwrap();
    assert_eq!(mark_state(dir).as_deref(), Some("moved"));

    // Its actor has still to pause, as long as it is the one that has it.
    let ask = "INSERT INTO settings(key,value) VALUES('session_ledger:pause_actor:'||?,'7')";
    main_db(dir).execute(ask, [S]).unwrap();
    let asked = [(S.to_owned(), "7".to_owned())];
    for point in ["after the session export", "after the return mark"] {
        let failed = faults::failing_at(point, give_back(store, &ledger, dir));
        assert!(failed.await.is_err(), "{point}");
        assert_eq!(mark_state(dir).as_deref(), Some("moved"), "{point}");
        let still = store.actors_to_pause().await.unwrap();
        assert_eq!(still, asked, "{point}");
    }
    let point = "after the return commit";
    faults::failing_at(point, give_back(store, &ledger, dir))
        .await
        .unwrap();
    assert_eq!(mark(dir), None);
    assert!(store.actors_to_pause().await.unwrap().is_empty());
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let running = start(&dir).await;
    let ledger = ledger(&dir).await;
    if std::env::var(WAY).is_ok_and(|way| way == "back") {
        give_back(&running.store, &ledger, &dir).await.unwrap();
    } else {
        seed(&running, &dir).await;
        take(&running.store, &ledger).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kill_at_any_step_leaves_the_session_with_one_owner() {
    // The step, the mark that it leaves, and whether the actor has the session.
    let there = [
        ("after the session mark", "moving", false),
        ("inside the ledger commit", "moving", false),
        ("after the session commit", "moving", true),
    ];
    let back = [
        ("after the session export", "moved", true),
        ("after the return mark", "moving", true),
        ("inside the ledger commit", "moving", true),
        ("after the return commit", "moving", false),
    ];
    let steps = there.map(|step| ("there", step)).into_iter();
    for (way, (point, left, actor)) in steps.chain(back.map(|step| ("back", step))) {
        let case = format!("{way}: {point}");
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        if way == "back" {
            imported(dir).await;
        }
        let (_, module) = module_path!().split_once("::").unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&format!("{module}::child"), "--exact", "--ignored"])
            .env(DIR, dir)
            .env(WAY, way)
            .env(KILL_AT, point)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(9), "{case}: {status}");
        assert_eq!(mark_state(dir).as_deref(), Some(left), "{case}");

        let old = rows_of(dir);
        for other in &OTHERS[..2] {
            let mut running = start(dir).await;
            if actor {
                running.left_out(other).await;
                assert_eq!(running.hub.actor_may_act(S), Ok(()), "{case}");
                running.stop().await;
                assert_eq!(rows_of(dir), old, "{case}");
                assert_eq!(mark_state(dir).as_deref(), Some("moved"), "{case}");
            } else {
                let queued = if way == "back" {
                    "from-the-actor"
                } else {
                    PERSON
                };
                assert_eq!(queue(&running, dir), [queued], "{case}");
                assert!(running.hub.actor_may_act(S).is_err(), "{case}");
                running.stop().await;
                assert_eq!(mark(dir), None, "{case}");
            }
        }
    }
}

fn person() -> serde_json::Value {
    json!({"kind": "admin", "account": "a-person"})
}

fn setting(dir: &Path, key: &str) -> Option<String> {
    let query = "SELECT value FROM settings WHERE key GLOB ? ORDER BY key DESC LIMIT 1";
    let mut settings = vec![main_db(dir).query_row(query, [key], |row| row.get(0))];
    settings.remove(0).ok()
}

/// A Controller that moved `S`, and whose main Store was then restored alone: it
/// has every session, and no mark. `S` has an overdue wakeup, a queue and an
/// overdue draft.
async fn restored_alone(dir: &Path) {
    imported(dir).await;
    set_mark(dir, None);
    let draft = json!([{"id": "draft", "text": "later", "cmid": "scheduled-draft",
        "schedule": {"fire_at_ms": 1, "delivery": "back"}}]);
    let query = "UPDATE sessions SET drafts=? WHERE id=?";
    let changed = main_db(dir).execute(query, [&draft.to_string(), S]);
    assert_eq!(changed.unwrap(), 1);
}

impl Running {
    /// Whatever anybody asks for, nothing leaves, and every session is there.
    async fn all_held(&mut self) {
        let hub = &self.hub;
        assert!(hub.session_info(S).is_some(), "{S} can be read");
        self.held_beside("").await;
    }

    /// The same, but `marked` has its mark, so only its row is shown.
    async fn held_beside(&mut self, marked: &str) {
        let hub = &self.hub;
        for id in [S].into_iter().chain(OTHERS).filter(|id| *id != marked) {
            assert!(hub.session_info(id).is_some(), "{id} can be read");
            assert!(hub.ensure_resident(id, "test").await.unwrap());
            assert!(hub.is_left_out(id) && hub.actor_may_act(id).is_err());
            let cmid = Some(format!("to-{id}"));
            let person = RequestCaller::Person;
            hub.submit(id, "text".to_owned(), Vec::new(), cmid, &person);
            hub.drain_now(id, &person);
            hub.set_paused(id, false);
        }
        for id in [S].into_iter().chain(OTHERS) {
            assert!(hub.is_left_out(id) && hub.actor_may_act(id).is_err());
        }
        assert!(self.reason().unwrap().contains("ledger"));
        let next = tokio::time::timeout(Duration::from_millis(500), self.dispatched.recv());
        assert!(next.await.is_err(), "nothing leaves");
    }

    /// The dispatcher gets this prompt, and no other one.
    async fn sends(&mut self, id: &str) {
        let person = RequestCaller::Person;
        assert!(self.hub.ensure_resident(id, "test").await.unwrap());
        let cmid = Some(format!("to-{id}"));
        self.hub
            .submit(id, "text".to_owned(), Vec::new(), cmid, &person);
        let next = tokio::time::timeout(Duration::from_secs(10), self.dispatched.recv());
        assert_eq!(next.await.unwrap().unwrap().session_id, id);
        self.sends_nothing().await;
    }

    async fn sends_nothing(&mut self) {
        let next = tokio::time::timeout(Duration::from_millis(500), self.dispatched.recv());
        assert!(next.await.is_err(), "nothing else leaves");
    }
}

/// The main Store was restored without its marks, and the ledger is not there.
/// Only the host still knows that sessions have moved.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_leaves_while_nobody_knows_which_sessions_moved() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    restored_alone(dir).await;
    let all = |dir: &Path| {
        let db = main_db(dir);
        let mut query = db.prepare("SELECT quote(id)||quote(queue)||quote(drafts)||quote(status) FROM sessions ORDER BY id").unwrap();
        let rows = query.query_map([], |row| row.get::<_, String>(0)).unwrap();
        rows.collect::<Result<Vec<_>, _>>().unwrap()
    };
    let (old, rows) = (rows_of(dir), all(dir));
    hide(dir);
    set_floor(dir, matrix_server_runtime::ledger_format::SESSIONS);
    for actors in [false, true] {
        let mut running = start_with(dir, actors).await.unwrap();
        running.all_held().await;
        assert_eq!(running.hub.awaited_actors(), []);
        running.stop().await;
        let now = (rows_of(dir), all(dir));
        assert_eq!(now, (old.clone(), rows.clone()), "{actors}");
    }

    // A later start changes nothing, also when the floor is gone, and also with
    // the empty ledger that a Home makes.
    std::fs::remove_file(floor(dir)).unwrap();
    drop(ledger(dir).await);
    let mut running = start(dir).await;
    running.all_held().await;
    assert_eq!(running.store.purge_deleted(0).await.unwrap(), 0);
    running.stop().await;
    assert_eq!((rows_of(dir), all(dir)), (old.clone(), rows));

    // With the right ledger only the session that moved is held.
    bring_back(dir);
    let mut running = start(dir).await;
    running.left_out(OTHERS[0]).await;
    running.stop().await;
    assert_eq!(mark_state(dir).as_deref(), Some("held"));
    assert_eq!(rows_of(dir), old);
    assert_eq!(setting(dir, "session_ledger:hold"), None);
}

/// The messages of errors.
#[derive(Clone, Default)]
struct Log(Arc<std::sync::Mutex<Vec<String>>>);

impl tracing::Subscriber for Log {
    fn enabled(&self, about: &tracing::Metadata<'_>) -> bool {
        *about.level() == tracing::Level::ERROR
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::Id {
        tracing::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::Id, _: &tracing::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut Message(self));
    }
    fn enter(&self, _: &tracing::Id) {}
    fn exit(&self, _: &tracing::Id) {}
}

struct Message<'a>(&'a Log);

impl tracing::field::Visit for Message<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0.0.lock().unwrap().push(format!("{value:?}"));
        }
    }
}

/// One line of the log, and the reason at each session.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_that_holds_every_session_says_why_and_what_to_do() {
    let floor = matrix_server_runtime::ledger_format::SESSIONS;
    let named = format!("the ledger floor of this host is {floor}");
    for (damaged, why) in [
        (false, "there is no ledger"),
        (true, "the ledger cannot be read"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let running = start(dir).await;
        seed(&running, dir).await;
        running.stop().await;
        std::fs::remove_dir_all(state(dir)).unwrap();
        if damaged {
            std::fs::create_dir_all(state(dir)).unwrap();
            std::fs::write(state(dir).join("home.sqlite3"), "no database").unwrap();
        }
        set_floor(dir, floor);
        let log = Log::default();
        let guard = tracing::subscriber::set_default(log.clone());
        let running = start(dir).await;
        drop(guard);
        let mut lines = log.0.lock().unwrap().clone();
        lines.retain(|line| line.contains("held"));
        assert_eq!(lines.len(), 1, "{lines:?}");
        let shown = running.hub.session_list_for_client(|_| true);
        assert_eq!(shown.len(), 6);
        let shown = shown
            .into_iter()
            .map(|row| row.history_unavailable.unwrap());
        for said in shown.chain(lines) {
            for part in [
                "all sessions are held",
                why,
                &named,
                "Nothing is sent, and nothing is lost",
                "`matrix operator session-hold`",
                "Then restart the Controller",
            ] {
                assert!(said.contains(part), "{part}: {said}");
            }
        }
        running.stop().await;
    }
}

/// Today's hosts are at a lower floor. They start as before.
#[tokio::test(flavor = "multi_thread")]
async fn a_floor_without_sessions_holds_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    set_floor(dir, matrix_server_runtime::ledger_format::SESSIONS - 1);
    let running = start(dir).await;
    seed(&running, dir).await;
    running.stop().await;
    let running = start(dir).await;
    assert_eq!(queue(&running, dir), [PERSON]);
    assert_eq!(running.store.every_session_held(), None);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_releases_every_session_until_the_next_one_moves() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let running = start(dir).await;
    seed(&running, dir).await;
    assert!(
        running
            .store
            .release_every_session(&person())
            .await
            .is_err()
    );
    running.stop().await;
    std::fs::remove_dir_all(state(dir)).unwrap();
    set_floor(dir, matrix_server_runtime::ledger_format::SESSIONS);
    let mut running = start(dir).await;
    running.all_held().await;
    let shown = running.store.show_hold().await.unwrap();
    assert_eq!(shown["hub"]["sessions"], 6, "{shown}");
    assert_eq!(shown["hub"]["sessions_with_a_queue"], 1, "{shown}");
    running
        .store
        .release_every_session(&person())
        .await
        .unwrap();
    // Not before the next start.
    running.all_held().await;
    running.stop().await;
    let running = start(dir).await;
    assert_eq!(running.store.every_session_held(), None);
    assert_eq!(queue(&running, dir), [PERSON]);
    let ledger = ledger(dir).await;
    take(&running.store, &ledger).await.unwrap();
    drop(ledger);
    running.stop().await;
    // The same accident once more: nobody has decided about it.
    set_mark(dir, None);
    std::fs::remove_dir_all(state(dir)).unwrap();
    let mut running = start(dir).await;
    running.all_held().await;
    running.stop().await;
}

/// `S` as a start holds it, with one prompt of its actor that may have left.
async fn held(dir: &Path) -> (Running, Ledger) {
    restored_alone(dir).await;
    held_as_it_is(dir).await
}

async fn held_as_it_is(dir: &Path) -> (Running, Ledger) {
    start(dir).await.stop().await;
    assert_eq!(mark_state(dir).as_deref(), Some("held"));
    let ledger = ledger(dir).await;
    let uncertain = commit(&ledger, |tx| {
        tx.execute(
            "INSERT INTO core_session_prompts(session_id,generation,epoch,item_id,cmid,origin,
                 sender,effect_id,stage,left_at_ms,changed_at_ms)
             VALUES(?,1,1,'item','may-have-left','{}','{}','effect','leaving',7,7)",
            [S],
        )?;
        tx.execute(
            "INSERT INTO core_session_items(session_id,item_id,body) VALUES(?,'waits','a secret')",
            [S],
        )?;
        Ok(())
    });
    uncertain.await.unwrap();
    (start(dir).await, ledger)
}

fn in_ledger(ledger: &Ledger, query: &'static str) -> Vec<String> {
    let rows = ledger.read(|db| {
        let mut query = db.prepare(query)?;
        let rows = query.query_map([S], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    });
    rows.unwrap()
}

const OWNER: &str = "SELECT owner||' '||generation FROM core_session_owners WHERE session_id=?";
const PROMPTS: &str = "SELECT cmid||' '||stage FROM core_session_prompts WHERE session_id=?";
const ITEMS: &str = "SELECT body FROM core_session_items WHERE session_id=?";

#[tokio::test(flavor = "multi_thread")]
async fn a_person_gives_a_held_session_to_the_hub() {
    use crate::store::session_marks::Side;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (mut running, ledger) = held(dir).await;
    let store = &running.store;
    let old = rows_of(dir);
    let shown = store.show_held_session(&ledger, S).await.unwrap();
    assert_eq!(shown["mark"]["state"], "held", "{shown}");
    assert_eq!(shown["hub"]["queued"], 3, "{shown}");
    assert_eq!(shown["hub"]["drafts"], 1, "{shown}");
    assert!(shown["hub"]["transcript_error"].is_null(), "{shown}");
    assert_eq!(shown["actor"]["queued_and_drafts"], 1, "{shown}");
    let last = json!({"id": "may-have-left", "at_ms": 7});
    assert_eq!(shown["actor"]["last_sent"], last, "{shown}");
    let unknown = json!(["may-have-left"]);
    assert_eq!(shown["actor"]["unknown_whether_sent"], unknown, "{shown}");
    for text in ["wake up", "a secret", "\"later\""] {
        assert!(!shown.to_string().contains(text), "{text}: {shown}");
    }

    // The ledger decides first. Until the main Store has it too, it is held.
    let settle = |keep| store.settle_held_session(&ledger, S, keep, &PERSON_JSON);
    let failed = faults::failing_at("after the settled owner", settle(Side::Hub));
    assert!(failed.await.is_err());
    assert_eq!(mark_state(dir).as_deref(), Some("held"));
    assert!(settle(Side::Actor).await.is_err(), "no actor has it now");
    settle(Side::Hub).await.unwrap();
    assert!(settle(Side::Hub).await.is_err(), "it is settled");
    assert_eq!(in_ledger(&ledger, OWNER), ["hub 1"]);
    assert_eq!(in_ledger(&ledger, PROMPTS), ["may-have-left parked"]);
    assert_eq!(in_ledger(&ledger, ITEMS), ["a secret"]);
    let decision = setting(dir, "session_ledger:decision:sess-moves:*").unwrap();
    let decision: serde_json::Value = serde_json::from_str(&decision).unwrap();
    assert_eq!(decision["kept"], "hub");
    assert_eq!(decision["by"], person());
    assert_eq!(decision["seen"]["hub"]["queued"], 3);
    running.left_out(OTHERS[0]).await;
    running.stop().await;
    let kept = |row: &String| {
        !row.contains("session_ledger:decision")
            && !row.contains("session_queue_paused")
            && !row.contains("session_pause_reason")
    };
    let now: Vec<_> = rows_of(dir).into_iter().filter(kept).collect();
    assert_eq!(now, old);

    // It is back, and its queue, wakeup and draft wait for a person.
    let mut running = start(dir).await;
    assert_eq!(queue(&running, dir)[0], PERSON);
    assert!(running.hub.session_info(S).unwrap().meta.paused);
    assert!(running.hub.ensure_resident(S, "test").await.unwrap());
    let program = crate::prompt_origin::RequestCaller::Automation;
    assert!(running.hub.needs_person(S, &program));
    running.hub.set_paused(S, false);
    running.hub.drain_now(S, &program);
    assert!(running.hub.session_info(S).unwrap().meta.paused);
    running.sends_nothing().await;
    running.sends(OTHERS[1]).await;
    running.stop().await;
}

/// "Send now" had to wait when the session was held. It passes a pause, but the
/// person did not know yet what the actor has sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_from_before_does_not_pass_the_pause_of_a_settled_session() {
    use crate::store::session_marks::Side;
    // Today the row has the request. Before that, the wait of the session named it.
    for on_row in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        restored_alone(dir).await;
        // Once it is held, nobody can change its rows any more.
        let db = main_db(dir);
        let wait = if on_row {
            let query = "UPDATE sessions SET queue=json_set(queue, '$[0].explicit',
                         json('{\"command\":\"send-now\"}')) WHERE id=?";
            assert_eq!(db.execute(query, [S]).unwrap(), 1);
            json!({"since": 1, "reason": "waiting for memory"})
        } else {
            json!({"since": 1, "reason": "waiting for memory", "explicit": true,
                "cmid": "send-now"})
        };
        let query = "INSERT INTO settings(key, value) VALUES(?, ?)";
        let key = format!("session_resource_wait:{S}");
        db.execute(query, [&key, &wait.to_string()]).unwrap();
        let (running, ledger) = held_as_it_is(dir).await;
        let store = &running.store;
        let settled = store.settle_held_session(&ledger, S, Side::Hub, &PERSON_JSON);
        settled.await.unwrap();
        running.stop().await;

        let mut running = start(dir).await;
        let hub = running.hub.clone();
        assert!(hub.ensure_resident(S, "test").await.unwrap());
        assert_eq!(
            queue(&running, dir)[0],
            PERSON,
            "{on_row}: it is still there"
        );
        assert!(!hub.explicit_wait(S), "{on_row}");
        assert_eq!(hub.held_send_replay(S, "send-now"), Some(false), "{on_row}");
        // What the maintenance does with a prompt that waits.
        hub.retry_explicit_wait(S);
        hub.retry_connected_head(S, None);
        running.sends_nothing().await;
        running.stop().await;
    }
}

static PERSON_JSON: std::sync::LazyLock<serde_json::Value> = std::sync::LazyLock::new(person);

#[tokio::test(flavor = "multi_thread")]
async fn a_person_leaves_a_held_session_to_its_actor() {
    use crate::store::session_marks::Side;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (running, ledger) = held(dir).await;
    let old = rows_of(dir);
    let store = &running.store;
    let settle = |id| store.settle_held_session(&ledger, id, Side::Actor, &PERSON_JSON);
    assert!(settle(OTHERS[0]).await.is_err(), "the Hub has it");
    settle(S).await.unwrap();
    // Not before the next start.
    assert!(running.hub.actor_may_act(S).is_err());
    running.stop().await;
    assert_eq!(mark(dir), Some(json!({"state": "moved", "generation": 1})));
    assert_eq!(in_ledger(&ledger, OWNER), ["actor 1"]);
    let paused = setting(dir, "session_ledger:pause_actor:sess-moves");
    let paused = paused.expect("the actor has to pause");
    assert_eq!(in_ledger(&ledger, PROMPTS), ["may-have-left leaving"]);
    let mut running = start(dir).await;
    running.left_out(OTHERS[1]).await;
    assert_eq!(running.hub.actor_may_act(S), Ok(()));
    // Its queue waits for a person, until the ledger says so itself.
    let asked = [(S.to_owned(), paused.clone())];
    let store = &running.store;
    assert_eq!(store.actors_to_pause().await.unwrap(), asked);
    // An answer to an earlier request does not end this one.
    store.actor_has_paused(S, "1").await.unwrap();
    assert_eq!(store.actors_to_pause().await.unwrap(), asked);
    for _ in 0..2 {
        store.actor_has_paused(S, &paused).await.unwrap();
        assert!(store.actors_to_pause().await.unwrap().is_empty());
    }
    // Nothing contradicts any more.
    let again = running
        .store
        .settle_held_session(&ledger, S, Side::Hub, &PERSON_JSON);
    assert!(again.await.is_err());
    running.stop().await;
    let decided = |row: &String| row.contains("session_ledger:decision");
    let (decision, now): (Vec<_>, Vec<_>) = rows_of(dir).into_iter().partition(decided);
    assert_eq!((decision.len(), now), (1, old));
}
