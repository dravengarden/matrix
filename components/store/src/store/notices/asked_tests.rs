//! Work moves only for a request, only at a start, and only while nothing is open.
use std::os::unix::process::ExitStatusExt as _;
use std::sync::{Arc, Mutex};

use super::*;
use crate::{
    actor_ledger::{Connection, HomeWriter, RecoveryEvidence, Startup},
    managed_calls::lifecycle::State,
    store::{
        fixtures::{managed_call, managed_call_in, session},
        preferences::faults::{KILL_AT, failing_at, meanwhile_at},
    },
};

#[path = "back_tests.rs"]
mod back;
#[path = "orders_tests.rs"]
mod orders;

const DIR: &str = "MATRIX_TEST_WORK_ASKED";
const MARKED: &str = "INSERT INTO settings(key,value)
    SELECT 'session_ledger:session:'||id, '{\"state\":\"moved\",\"generation\":1}' FROM sessions";
const LEASES: &str = "CREATE TABLE IF NOT EXISTS core_session_leases(
        session_id TEXT, kind TEXT, work_id TEXT, state TEXT);
    CREATE TABLE IF NOT EXISTS core_session_notices(session_id TEXT, notice_id TEXT, state TEXT);";
const DEFINITION: &str = "INSERT INTO subagent_definitions(parent_session_id,name,description,
    system_prompt,created_at_ms,updated_at_ms) VALUES ('a','helper','help','look',1,1)";
const WATCH: &str = "INSERT INTO peer_watches(sender,target,prompt,kind,started_at_ms,generation,
        sender_created_at_ms,target_created_at_ms) VALUES ('a','b','p','submit',1,'last',1,1)";

struct Host {
    dir: std::path::PathBuf,
    store: Store,
    /// As another process sees the main Store.
    db: Connection,
    ledger: Ledger,
}

impl Host {
    /// One finished call, with both sessions at actors.
    async fn new(dir: &Path) -> Self {
        let host = Self::open(dir).await;
        for id in ["a", "b"] {
            host.store.insert_session(&session(id)).await.unwrap();
        }
        let (mut now, request) = managed_call(["a", "c", "b", "r"], "look", true, 1);
        host.store.admit_managed_call(&now, &request).await.unwrap();
        for step in [State::Starting, State::Running, State::Completed] {
            let next = managed_call_in(&now, step, 2);
            assert!(host.store.advance_managed_call(&now, &next).await.unwrap());
            now = next;
        }
        host.main("UPDATE managed_call_notices SET state='consumed'");
        host.main(MARKED);
        host
    }

    async fn open(dir: &Path) -> Self {
        std::fs::create_dir_all(dir.join("home")).unwrap();
        let file = dir.join("main.sqlite");
        let url = format!("sqlite://{}?mode=rwc", file.display());
        let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
        store.migrate().await.unwrap();
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let home = dir.join("home");
        let writer = HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap();
        let text = format!(r#"{{"schema":1,"readerSchema":{}}}"#, ledger_format::WORK);
        std::fs::write(dir.join("floor"), text).unwrap();
        store.may_write_work_for_test();
        let floor = dir.join("floor");
        let place = store.locate_notices(Some(&home), Some(&floor));
        place.await.unwrap();
        Self {
            dir: dir.to_owned(),
            store,
            db: Connection::open(file).unwrap(),
            ledger: Ledger::start(writer),
        }
    }

    fn main(&self, change: &str) {
        self.db.execute_batch(change).unwrap();
    }

    fn floor(&self) -> std::path::PathBuf {
        self.dir.join("floor")
    }

    async fn ask(&self, to: DomainPlace) -> Result<()> {
        self.store.ask_work(to, Some(&self.floor())).await
    }

    /// What a start does. Every one gets a new hold.
    async fn start(&self) -> Option<Asked> {
        let floor = self.floor();
        let hold = self.store.hold_notices_at_start(Some(&floor)).await;
        let hold = match hold {
            Ok(hold) => hold,
            Err(_) => Some(self.store.hold_notices_late()),
        };
        if let Some(hold) = hold {
            let home = self.dir.join("home");
            let moves = self
                .store
                .move_asked_work(&hold, &home, &self.ledger, Some(&floor));
            moves.await;
        }
        self.store.work_asked().await.unwrap()
    }

    fn session_rows(&self) -> i64 {
        let db = Connection::open(self.dir.join("main.sqlite")).unwrap();
        let sql = "SELECT count(*) FROM managed_agent_calls";
        db.query_row(sql, [], |row| row.get(0)).unwrap()
    }
}

/// Everything that a database has, but for its rows.
fn tables(db: &Connection) -> Vec<String> {
    let sql = "SELECT name||coalesce(sql,'') FROM sqlite_schema ORDER BY 1";
    let mut query = db.prepare(sql).unwrap();
    let all = query.query_map([], |row| row.get(0)).unwrap();
    all.map(Result::unwrap).collect()
}

fn why(asked: Option<Asked>) -> String {
    let asked = asked.expect("something was asked");
    assert_eq!(asked.step, Step::Waiting);
    asked.reason.expect("it was refused")
}

/// The first release that can write the work, on a host that allows it.
#[tokio::test]
async fn nothing_moves_without_a_request() {
    for at_actors in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::new(dir.path()).await;
        if !at_actors {
            host.main("DELETE FROM settings WHERE key='session_ledger:session:a'");
        }
        assert!(host.store.may_move_work(Some(&host.floor())));
        let hold = host.store.hold_notices_at_start(Some(&host.floor())).await;
        assert!(hold.unwrap().is_none(), "nothing waits for it");
        // Even with the hold in hand it moves nothing.
        assert_eq!(host.start().await, None);
        let hold = host.store.hold_notices_late();
        let (home, floor) = (host.dir.join("home"), host.floor());
        let moves = host
            .store
            .move_asked_work(&hold, &home, &host.ledger, Some(&floor));
        moves.await;
        assert_eq!(host.store.work_place().await, DomainPlace::Main);
        assert_eq!(host.store.work_asked().await.unwrap(), None);
    }
}

#[tokio::test]
async fn a_request_needs_a_release_a_host_and_no_session_in_the_hub() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path()).await;
    let no_floor = host.store.ask_work(DomainPlace::Home, None).await;
    let refused = no_floor.unwrap_err().to_string();
    assert_eq!(refused, "rollback_release_unverified");
    host.main("DELETE FROM settings WHERE key='session_ledger:session:a'");
    let refused = host.ask(DomainPlace::Home).await.unwrap_err().to_string();
    assert!(
        refused.starts_with("1 sessions are in the Hub"),
        "{refused}"
    );
    assert_eq!(host.store.work_asked().await.unwrap(), None);

    // One that came back to the Hub after the request.
    host.main("DELETE FROM settings WHERE key LIKE 'session_ledger:session:%'");
    host.main(MARKED);
    host.ask(DomainPlace::Home).await.unwrap();
    host.main("DELETE FROM settings WHERE key='session_ledger:session:a'");
    assert!(why(host.start().await).contains("sessions are in the Hub"));
    assert_eq!(host.store.work_place().await, DomainPlace::Main);
}

/// Each kind of open work alone refuses the move, stays as it is, and is named.
#[tokio::test]
async fn open_work_is_waited_for_and_never_touched() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path()).await;
    host.ask(DomainPlace::Home).await.unwrap();
    let notice = "UPDATE managed_call_notices SET";
    let main = [
        (
            WATCH.to_owned(),
            "DELETE FROM peer_watches".to_owned(),
            "peer watch",
        ),
        (
            format!("{notice} state='enqueued'"),
            format!("{notice} state='consumed'"),
            "managed call notice",
        ),
        (
            format!("{notice} state='unknown', reason='dispatch_unconfirmed'"),
            format!("{notice} state='consumed', reason=NULL"),
            "managed call notice",
        ),
    ];
    // A call that waits for its start.
    host.main("DELETE FROM settings WHERE key LIKE 'session_ledger:session:%'");
    let (queued, request) = managed_call(["a", "q", "b", "r2"], "later", false, 3);
    let admitted = host.store.admit_managed_call(&queued, &request).await;
    admitted.unwrap();
    host.main(MARKED);
    let said = why(host.start().await);
    assert!(said.contains("1 managed call (q)"), "{said}");
    let ended = managed_call_in(&queued, State::Failed, 4);
    let ended = host.store.advance_managed_call(&queued, &ended).await;
    assert!(ended.unwrap());
    let mut tries = 1;
    for (open, over, name) in main {
        host.main(&open);
        let before = (tables(&host.db), host.ledger.read(|db| Ok(tables(db))));
        let asked = host.start().await;
        // Not even a trigger or an empty table is new.
        let after = (tables(&host.db), host.ledger.read(|db| Ok(tables(db))));
        assert_eq!((after.0, after.1.unwrap()), (before.0, before.1.unwrap()));
        tries += 1;
        assert_eq!(asked.as_ref().unwrap().tries, tries);
        let said = why(asked);
        assert!(said.contains(&format!("1 {name} (")), "{name}: {said}");
        assert_eq!(host.store.work_place().await, DomainPlace::Main);
        // It is still open, and may go on at once.
        host.main(&over);
    }
    let sessions = Connection::open(host.dir.join("home/home.sqlite3")).unwrap();
    sessions.execute_batch(LEASES).unwrap();
    for (open, over, name) in [
        (
            "INSERT INTO core_session_leases VALUES('a','call','c','kept')",
            "UPDATE core_session_leases SET state='ended'",
            "lease of a call",
        ),
        (
            "INSERT INTO core_session_notices VALUES('a','call-notice:c','sent')",
            "UPDATE core_session_notices SET state='over'",
            "notice in a session",
        ),
    ] {
        sessions.execute_batch(open).unwrap();
        let said = why(host.start().await);
        assert!(said.contains(&format!("1 {name} (")), "{name}: {said}");
        sessions.execute_batch(over).unwrap();
    }
    let done = host.start().await.unwrap();
    assert_eq!((done.step, done.reason, done.tries), (Step::Done, None, 7));
    assert_eq!(host.store.work_place().await, DomainPlace::Home);
}

#[tokio::test]
async fn a_request_ends_after_a_day_or_when_it_is_withdrawn() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path()).await;
    host.ask(DomainPlace::Home).await.unwrap();
    host.ask(DomainPlace::Main).await.unwrap();
    assert_eq!(host.start().await.unwrap().step, Step::Withdrawn);

    host.ask(DomainPlace::Home).await.unwrap();
    host.main(WATCH);
    let refused = why(host.start().await);
    host.main("DELETE FROM peer_watches");
    let mut asked = host.store.work_asked().await.unwrap().unwrap();
    assert_eq!(asked.until_ms - asked.asked_at_ms, VALID_MS);
    // A day ago, and from the future: neither lasts.
    for by in [-VALID_MS, 2 * VALID_MS] {
        asked.asked_at_ms += by;
        asked.until_ms += by;
        asked.step = Step::Waiting;
        host.store.note_work(&asked).await.unwrap();
        let ended = host.start().await.unwrap();
        assert_eq!(ended.step, Step::Expired);
        assert_eq!(ended.reason.as_ref(), Some(&refused));
        assert_eq!(host.store.work_place().await, DomainPlace::Main);
    }
}

/// Work that starts while the move runs is seen by the last look, or refused. The
/// forced moments are all there are between the first mark and the commit.
#[tokio::test]
async fn work_that_starts_meanwhile_is_refused_or_stops_the_move() {
    for point in [
        "before the mark",
        "after the mark",
        "before the ledger commit",
    ] {
        for in_ledger in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let host = Host::new(dir.path()).await;
            host.ask(DomainPlace::Home).await.unwrap();
            let home = host.dir.join("home/home.sqlite3");
            let sessions = Connection::open(&home).unwrap();
            sessions.execute_batch(LEASES).unwrap();
            let (file, lease) = if in_ledger {
                (
                    home,
                    "INSERT INTO core_session_leases VALUES('a','watch','w','granted')",
                )
            } else {
                (host.dir.join("main.sqlite"), WATCH)
            };
            let began = Arc::new(Mutex::new(None));
            let seen = Arc::clone(&began);
            let begins = move || {
                let db = Connection::open(&file).unwrap();
                *seen.lock().unwrap() = Some(db.execute(lease, []).is_ok());
            };
            let asked = meanwhile_at(point, begins, host.start()).await.unwrap();
            let began = began.lock().unwrap().expect("the point was reached");
            let moved = host.store.work_place().await == DomainPlace::Home;
            // Never both, and never neither.
            assert_eq!(moved, !began, "{point}, in the ledger: {in_ledger}");
            assert_eq!(asked.step == Step::Done, moved);
            let marked = point != "before the mark";
            assert_eq!(began, in_ledger || !marked, "{point}");
        }
    }
}

/// A failure at any point leaves all the work on one side, and says so.
#[tokio::test]
async fn a_failed_move_is_known_and_tried_again() {
    for (point, there) in [
        ("before the mark", false),
        ("after the mark", false),
        ("before the ledger commit", false),
        ("after the ledger commit", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::new(dir.path()).await;
        host.ask(DomainPlace::Home).await.unwrap();
        let asked = failing_at(point, host.start()).await.unwrap();
        assert_eq!(asked.step == Step::Done, there, "{point}");
        assert_eq!(host.start().await.unwrap().step, Step::Done, "{point}");
        assert_eq!(host.store.work_place().await, DomainPlace::Home);
    }
}

/// The start of a process that is killed at some point.
#[tokio::test]
#[ignore = "started by a_killed_start_leaves_the_work_on_one_side"]
async fn child() {
    let Some(dir) = std::env::var_os(DIR) else {
        return;
    };
    let host = Host::open(Path::new(&dir)).await;
    host.start().await;
}

/// Start another process on `dir`, which gets SIGKILL at `point`.
fn kill_a_start_at(point: &str, dir: &Path) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(KILL_AT, point)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{point}: {status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_start_leaves_the_work_on_one_side() {
    for (point, there) in [
        ("after the note", false),
        ("before the mark", false),
        ("between the first marks", false),
        ("after the mark", false),
        ("before the ledger commit", false),
        ("after the ledger commit", true),
        ("before the end is noted", true),
        ("between the last marks", true),
        ("after the end is noted", true),
        ("before the answer is noted", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::new(dir.path()).await;
        host.ask(DomainPlace::Home).await.unwrap();
        let rows = host.session_rows();
        drop(host);
        kill_a_start_at(point, dir.path());

        let host = Host::open(dir.path()).await;
        let place = host.store.work_place().await;
        assert_eq!(place == DomainPlace::Home, there, "{point}");
        assert_eq!(host.takes(DEFINITION), !there, "{point}");
        assert_eq!(host.session_rows(), rows, "{point}");
        let asked = host.start().await.unwrap();
        // A start that ended in its try may have ended because of it.
        let step = if there { Step::Done } else { Step::Stopped };
        assert_eq!(asked.step, step, "{point}");
        assert_eq!(host.store.work_place().await, place, "{point}");
        if !there {
            assert_eq!(host.start().await.unwrap().step, Step::Stopped);
            host.ask(DomainPlace::Home).await.unwrap();
            assert_eq!(host.start().await.unwrap().step, Step::Done, "{point}");
        }
    }
}

/// Even a definition with no turns must stay with its parent. Exercise the race
/// after preflight too, when the triggers exist but the mark is still absent.
#[tokio::test]
async fn managed_subagents_move_only_when_empty() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::new(dir.path()).await;
    host.ask(DomainPlace::Home).await.unwrap();
    let file = dir.path().join("main.sqlite");
    let insert = move || {
        let db = Connection::open(&file).unwrap();
        db.execute(DEFINITION, []).unwrap();
    };
    let reason = why(meanwhile_at("before the mark", insert, host.start()).await);
    assert!(reason.contains("subagent_definitions"), "{reason}");
    assert_eq!(host.store.work_place().await, DomainPlace::Main);
    let removed = host.db.execute("DELETE FROM subagent_definitions", []);
    assert_eq!(removed.unwrap(), 1);
    host.goes(DomainPlace::Home).await;
    assert!(!host.takes(DEFINITION));
    for table in [
        "subagent_definitions",
        "subagent_sessions",
        "subagent_turns",
        "subagent_notices",
    ] {
        let triggers = "SELECT count(*) FROM sqlite_schema WHERE type='trigger'
            AND tbl_name=?1 AND name IN (?1||'_moved_insert',?1||'_moved_update',?1||'_moved_delete')";
        let count: i64 = host.db.query_row(triggers, [table], |r| r.get(0)).unwrap();
        assert_eq!(count, 3, "{table}");
    }
    host.goes(DomainPlace::Main).await;
    assert!(host.takes(DEFINITION));
}
