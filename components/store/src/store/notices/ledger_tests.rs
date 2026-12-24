//! The import of the notices, and what holds the main Store back.
use std::path::{Path, PathBuf};

use super::{super::start::NoticeHold, *};
use crate::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup},
    store::{fixtures::session, preferences::faults::failing_at},
};

struct Host {
    dir: tempfile::TempDir,
    store: Store,
    db: Connection,
    ledger: Ledger,
    hold: NoticeHold,
}

fn floor(dir: &Path, reader: u32) -> PathBuf {
    let path = dir.join("floor");
    let text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
    std::fs::write(&path, text).unwrap();
    path
}

const OLD: &str = "
    INSERT INTO managed_call_notices VALUES
        ('call-notice:a','a','s','consumed',5,'cmd','ep',7,'turn_completed','key',1,9),
        ('call-notice:b','b','s','unknown',NULL,NULL,NULL,NULL,'echo_unreadable',NULL,2,3);
    INSERT INTO background_command_notices(completion_id,command_id,parent_session_id,
        clear_generation,state,reason,notice_text,created_at_ms,updated_at_ms)
    VALUES ('bg-command-notice:c','c','s',4,'consumed','result_read','done \"c\"',3,4);
    INSERT INTO workflow_notices(completion_id,workflow_id,parent_session_id,
        clear_generation,state,reason,notice_text,created_at_ms,updated_at_ms)
    VALUES ('workflow-notice:w','w','s',0,'unknown','dispatch_unconfirmed','',3,4);
    INSERT INTO peer_notices(completion_id,parent_session_id,notice_kind,state,echo_seq,
        reason,notice_text,delivery_cmid,created_at_ms,updated_at_ms)
    VALUES ('session-notice:p','s','single','unknown',8,'worker_stopped','x',
        'session-notice:p2',5,6);";

impl Host {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        floor(dir.path(), ledger_format::WORKFLOWS);
        let file = dir.path().join("main.sqlite");
        let url = format!("sqlite://{}?mode=rwc", file.display());
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store.insert_session(&session("s")).await.unwrap();
        let db = Connection::open(file).unwrap();
        db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        db.execute_batch(OLD).unwrap();
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let writer = HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap();
        Self {
            dir,
            hold: store.hold_notices().unwrap(),
            store,
            db,
            ledger: Ledger::start(writer),
        }
    }

    async fn move_there(&self) -> Result<()> {
        let floor = self.dir.path().join("floor");
        let home = self.dir.path().join("home");
        self.store
            .move_notices_for_test(&self.hold, &home, &self.ledger, &floor)
            .await
    }

    /// Whether the main Store takes a new notice and a change of an old one.
    fn writable(&self) -> [bool; 2] {
        [
            "INSERT INTO managed_call_notices(completion_id,call_id,parent_session_id,state,
                 reason,created_at_ms,updated_at_ms)
             VALUES ('call-notice:new','new','s','consumed','x',1,1)",
            "UPDATE peer_notices SET updated_at_ms=updated_at_ms+1",
        ]
        .map(|change| {
            let probe = self.db.unchecked_transaction().unwrap();
            probe.execute(change, []).is_ok()
        })
    }
}

#[tokio::test]
async fn settled_notices_move_with_every_column() {
    let host = Host::new().await;
    host.move_there().await.unwrap();
    let rows = host.ledger.read(NoticeTables::read).unwrap();
    assert_eq!(rows.len(), 5);
    let peer = rows
        .iter()
        .find(|row| row.notice == "session-notice:p")
        .unwrap();
    assert_eq!(
        (peer.delivery.as_str(), peer.echo_seq),
        ("session-notice:p2", Some(8))
    );
    // Every column is in the row or in `old`.
    for (kind, _) in MOVES {
        let table = kind_table(kind);
        let row = rows
            .iter()
            .find(|row| row.notice.starts_with(kind.prefix()));
        let old: serde_json::Map<String, Value> = match row {
            Some(row) => serde_json::from_str(&row.old).unwrap(),
            None => continue,
        };
        let sql = format!("SELECT name FROM pragma_table_info('{table}')");
        let mut query = host.db.prepare(&sql).unwrap();
        let names = query.query_map([], |row| row.get::<_, String>(0)).unwrap();
        for name in names.map(Result::unwrap) {
            let kept = COMMON.contains(&name.as_str()) || old.contains_key(&name);
            assert!(kept, "{table}.{name}");
        }
    }
    let call = rows
        .iter()
        .find(|row| row.notice == "call-notice:a")
        .unwrap();
    let old: Value = serde_json::from_str(&call.old).unwrap();
    assert_eq!(old["dispatch_command_id"], "cmd");
    assert_eq!(old["last_undelivered_key"], "key");

    // The actor finds those that a late echo or end of a turn can settle.
    let following = host.ledger.read(|db| following(db, "s")).unwrap();
    let ids: Vec<&str> = following.iter().map(|entry| entry.id.as_str()).collect();
    assert_eq!(
        ids,
        ["call-notice:b", "workflow-notice:w", "session-notice:p"]
    );
    assert!(
        host.ledger
            .read(|db| one(db, "other", "call-notice:b"))
            .is_err()
    );

    // The old rows stay as they are, and a deleted session takes them along.
    assert_eq!(host.writable(), [false, false]);
    host.db
        .execute(
            "DELETE FROM managed_call_notices WHERE parent_session_id='s'",
            [],
        )
        .unwrap();
    host.move_there().await.unwrap();
}

/// Open notices of every kind, in each of the three ways.
const OPEN: &str = "
    UPDATE managed_call_notices SET state='enqueued', reason=NULL, echo_seq=NULL,
        dispatch_started_at_ms=7 WHERE call_id='a';
    UPDATE managed_call_notices SET state='accepted', reason=NULL, echo_seq=6
        WHERE call_id='b';
    UPDATE background_command_notices SET state='enqueued', reason=NULL;
    UPDATE workflow_notices SET state='enqueued', reason=NULL, notice_text='flow';
    UPDATE peer_notices SET state='enqueued', reason=NULL, echo_seq=NULL, delivery_cmid=NULL;
    INSERT INTO approval_notices(completion_id,approval_id,parent_session_id,outcome,
        clear_generation,state,notice_text,created_at_ms,updated_at_ms)
    VALUES ('approval-notice:x','x','s','declined',0,'enqueued','declined',1,1);";

#[tokio::test]
async fn open_notices_move_as_they_are() {
    let host = Host::new().await;
    host.db.execute_batch(OPEN).unwrap();
    let main = NoticeTables::read_main(&host.store).await.unwrap();
    for _ in 0..2 {
        host.move_there().await.unwrap();
        assert_eq!(host.ledger.read(NoticeTables::read).unwrap(), main);
    }
    let open = host.ledger.read(left).unwrap();
    let as_left: Vec<_> = open
        .iter()
        .map(|one| (one.entry.id.as_str(), one.entry.left.unwrap()))
        .collect();
    assert_eq!(
        as_left,
        [
            ("approval-notice:x", Left::Unsent),
            ("call-notice:a", Left::HandedOut),
            ("call-notice:b", Left::Arrived),
            ("bg-command-notice:c", Left::Unsent),
            ("workflow-notice:w", Left::Unsent),
            ("session-notice:p", Left::Unsent),
        ]
    );
    for one in &open {
        // Nothing is waiting to be said, and nothing says that it was.
        assert_eq!((&one.entry.tell, one.entry.revision), (&None, 0));
        let past = past_the_hub(&host, &one.entry.notice.delivery);
        let arrived = one.entry.left == Some(Left::Arrived);
        assert_eq!(past, arrived, "{}", one.entry.id);
    }
    assert_eq!(open[3].old("notice_text"), "done \"c\"");
    assert_eq!(open[3].old("clear_generation"), 4);
    assert_eq!(open[1].old("dispatch_started_at_ms"), 7);
}

fn past_the_hub(host: &Host, delivery: &str) -> bool {
    host.ledger
        .read(|db| super::past_the_hub(db, "s", delivery))
        .unwrap()
}

/// One that the actor cannot continue exactly keeps all of them where they are.
#[tokio::test]
async fn a_notice_that_does_not_fit_keeps_all_in_the_main_store() {
    for (what, change) in [
        (
            "a tool still waits for it",
            "UPDATE workflow_notices SET state='pending_sync', reason=NULL",
        ),
        (
            "accepted without an echo",
            "UPDATE managed_call_notices SET state='accepted', reason=NULL, echo_seq=NULL",
        ),
        (
            "echoed, but waiting",
            "UPDATE peer_notices SET state='enqueued', reason=NULL, echo_seq=4",
        ),
        (
            "waiting for a reason",
            "UPDATE background_command_notices SET state='enqueued', reason='x'",
        ),
        (
            "half a claim",
            "UPDATE background_command_notices SET state='enqueued', reason=NULL,
                 dispatch_command_id='cmd'",
        ),
        (
            "nothing to say",
            "UPDATE workflow_notices SET state='enqueued', reason=NULL, notice_text=''",
        ),
        (
            "its prompt has another ID",
            "UPDATE peer_notices SET delivery_cmid='session-notice:p2'",
        ),
        (
            "no such call",
            "UPDATE managed_call_notices SET state='enqueued', reason=NULL, echo_seq=NULL,
                 dispatch_command_id=NULL, dispatch_started_at_ms=NULL WHERE call_id='a'",
        ),
    ] {
        let host = Host::new().await;
        host.db.execute_batch(OPEN).unwrap();
        host.db.execute(change, []).unwrap();
        let error = host.move_there().await.unwrap_err();
        assert!(format!("{error:#}").contains("cannot move"), "{error:#}");
        assert_eq!(host.writable(), [true, true], "{what}");
        assert!(!host.store.notices_tell_themselves().await.unwrap());
    }
}

/// Whoever hands out or settles a notice asks first, and then nothing holds them.
#[tokio::test]
async fn notices_are_held_only_before_anything_has_one() {
    let host = Host::new().await;
    assert!(!host.store.notices_go_on());
    assert!(host.store.hold_notices().is_err(), "held once");
    let store = host.store.clone();
    let ready = store.notices_ready();
    tokio::pin!(ready);
    let soon = std::time::Duration::from_millis(50);
    assert!(tokio::time::timeout(soon, &mut ready).await.is_err());
    let other = Host::new().await;
    let (home, floor) = (host.dir.path().join("home"), host.dir.path().join("floor"));
    let moved = host
        .store
        .move_notices_for_test(&other.hold, &home, &host.ledger, &floor);
    assert!(moved.await.is_err(), "the hold of another Store");
    drop(host.hold);
    ready.await;
    assert!(store.notices_go_on());
    assert!(store.hold_notices().is_err(), "too late");
}

#[tokio::test]
async fn a_move_that_fails_leaves_the_main_store_as_it_was() {
    let host = Host::new().await;
    host.db.execute_batch(OPEN).unwrap();
    floor(host.dir.path(), ledger_format::WORKFLOWS - 1);
    assert!(host.move_there().await.is_err());
    assert_eq!(host.writable(), [true, true]);
    floor(host.dir.path(), ledger_format::WORKFLOWS);
    for point in ["after the mark", "before the ledger commit"] {
        assert!(failing_at(point, host.move_there()).await.is_err());
        assert_eq!(host.writable(), [true, true], "{point}");
    }
    // The commit decides, also when its answer is lost.
    failing_at("after the ledger commit", host.move_there())
        .await
        .unwrap();
    assert_eq!(host.writable(), [false, false]);
    assert_eq!(host.ledger.read(NoticeTables::read).unwrap().len(), 6);
    assert_eq!(host.ledger.read(left).unwrap().len(), 6);
}

#[tokio::test]
async fn this_release_does_not_move_them() {
    let host = Host::new().await;
    let floor = host.dir.path().join("floor");
    let home = host.dir.path().join("home");
    let moved = host
        .store
        .move_notices(&host.hold, &home, &host.ledger, &floor)
        .await;
    assert!(format!("{:#}", moved.unwrap_err()).contains("rollback_release_unverified"));
    assert_eq!(host.writable(), [true, true]);
}
