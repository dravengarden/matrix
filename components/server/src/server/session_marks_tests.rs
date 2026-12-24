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

fn main_db(dir: &Path) -> Connection {
    let db = Connection::open(dir.join("main.sqlite")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db
}

async fn try_start(dir: &Path) -> anyhow::Result<Running> {
    let mut args = ServeArgs::test_plugin_check(&dir.join("data"));
    let config = dir.join("home.json");
    std::fs::write(&config, json!({"state_dir": state(dir)}).to_string())?;
    std::fs::create_dir_all(state(dir))?;
    std::fs::create_dir_all(&args.data_dir)?;
    args.home_admission_config = Some(config);
    let main = dir.join("main.sqlite");
    args.database_url = Some(format!("sqlite://{}?mode=rwc", main.display()));
    let plugins = PluginDir::open(&args.data_dir)?;
    let mut lifetime = PersistenceLifetime::default();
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
    for (broken, other) in [(false, OTHERS[0]), (true, OTHERS[1])] {
        if broken {
            std::fs::write(state(dir).join("home.sqlite3"), "no database").unwrap();
        }
        let mut running = start(dir).await;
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
    // The commit is done, so the move is, whatever happened after it.
    let point = "after the session commit";
    faults::failing_at(point, take(store, &ledger))
        .await
        .unwrap();
    assert_eq!(mark_state(dir).as_deref(), Some("moved"));

    for point in ["after the session export", "after the return mark"] {
        let failed = faults::failing_at(point, give_back(store, &ledger, dir));
        assert!(failed.await.is_err(), "{point}");
        assert_eq!(mark_state(dir).as_deref(), Some("moved"), "{point}");
    }
    let point = "after the return commit";
    faults::failing_at(point, give_back(store, &ledger, dir))
        .await
        .unwrap();
    assert_eq!(mark(dir), None);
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
