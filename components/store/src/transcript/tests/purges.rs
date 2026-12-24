//! The ledger follows a purge of the main Store, and only that.

use rusqlite::Connection;

use super::forks::{World, world};
use super::lineage::{NEXT, PARENT, edge, rows};
use crate::actor_ledger::{CoreTx, WriteClass};
use crate::store::fixtures::leave_one_connection;
use crate::transcript::purge::forget_some;
use crate::transcript::sqlite::TranscriptTables;

impl World {
    fn main(&self, sql: &str) {
        self.old.db.execute_batch(sql).unwrap();
    }

    fn home_db(&self) -> Connection {
        Connection::open(self.home.path().join("home.sqlite3")).unwrap()
    }

    /// The retention of a deleted session has ended.
    async fn purge(&self, id: &str) {
        self.store().delete_session(id).await.unwrap();
        self.main("UPDATE sessions SET deleted_at_ms = 1 WHERE deleted_at_ms IS NOT NULL");
        assert_eq!(self.store().purge_deleted(1).await.unwrap(), 1);
    }

    async fn forget(&self) -> usize {
        self.store().forget_purged_transcripts().await.unwrap()
    }

    /// What the main Store still notes about sessions in the ledger.
    /// That the ledger names images is noted for good, and left out.
    async fn notes(&self) -> Vec<String> {
        let notes = "SELECT key FROM settings WHERE key LIKE 'transcript_ledger:%:%' ORDER BY key";
        self.store().texts(notes).await
    }

    /// Everything that the ledger has of any session.
    fn all(&self) -> Vec<(String, String)> {
        let tables = [
            "sessions",
            "rows",
            "images",
            "positions",
            "skipped",
            "ops",
            "inbox",
            "forks",
        ];
        let counts = tables.map(|table| {
            format!("SELECT '{table}', CAST(count(*) AS TEXT) FROM core_transcript_{table}")
        });
        let objects = "SELECT 'objects', CAST(count(*) AS TEXT) FROM core_objects";
        let query = format!("{} UNION ALL {objects}", counts.join(" UNION ALL "));
        let counts = self.home.pairs(&query).into_iter();
        counts.filter(|(_, count)| count != "0").collect()
    }
}

/// So many rows, one of them so large that it is an Object, and a position.
fn grow(world: &World) {
    let db = world.home_db();
    db.execute(
        "INSERT INTO core_transcript_positions VALUES(?,'epoch',7,1)",
        [PARENT],
    )
    .unwrap();
    db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 100 UNION ALL SELECT i+1 FROM n WHERE i<1400)
         INSERT INTO core_transcript_rows(session_id,seq,event_kind,payload,created_at_ms,
             updated_at_ms) SELECT ?,i,'update','{}',1,1 FROM n",
        [PARENT],
    )
    .unwrap();
}

#[tokio::test]
async fn a_purge_takes_the_rows_and_the_marks_along() {
    let world = world().await;
    grow(&world);
    let mut large = rows().remove(0);
    large.seq = NEXT;
    if let crate::agent_model::Event::Update { update } = &mut large.event {
        update["content"] = serde_json::json!({"type": "text", "text": "x".repeat(300_000)});
    }
    world.home.append(PARENT, vec![large]).await;
    assert!(world.all().iter().any(|(table, _)| table == "objects"));

    // A deleted session can still come back.
    world.store().delete_session(PARENT).await.unwrap();
    let before = world.all();
    assert_eq!(world.forget().await, 0);
    assert_eq!(world.all(), before);
    assert!(world.store().marks_moved_sessions().await.unwrap());

    world.main("UPDATE sessions SET deleted_at_ms = 1 WHERE deleted_at_ms IS NOT NULL");
    assert_eq!(world.store().purge_deleted(1).await.unwrap(), 1);
    assert_eq!(world.all(), before, "the main Store goes first");
    assert_eq!(world.forget().await, 1);
    assert_eq!(world.all(), []);
    assert_eq!(world.notes().await, Vec::<String>::new());
    assert!(!world.store().marks_moved_sessions().await.unwrap());
    assert_eq!(world.forget().await, 0);
}

#[tokio::test]
async fn a_missing_session_without_a_purge_keeps_its_rows() {
    let world = world().await;
    let (before, notes) = (world.all(), world.notes().await);
    // The main Store is a copy from before the session was there.
    world.main("DELETE FROM sessions WHERE id = 'parent'; DELETE FROM session_purges");
    assert_eq!(world.forget().await, 0);
    assert_eq!((world.all(), world.notes().await), (before, notes));
}

#[tokio::test]
async fn a_fork_keeps_its_rows_after_the_purge_until_it_goes() {
    let world = world().await;
    world.fork(&edge("fork", 9)).await.unwrap();
    world.purge(PARENT).await;
    for _ in 0..2 {
        assert_eq!(world.forget().await, 0);
        assert_eq!(world.holds(), ["parent for fork 0..9"]);
        assert_eq!(world.ledger().1.len(), 9);
        assert_eq!(world.shown("fork").await.len(), 9);
        assert_eq!(world.notes().await.len(), 1, "the fork needs the mark");
    }
    world.purge("fork").await;
    assert_eq!(world.forget().await, 1);
    assert_eq!(world.all(), []);
    assert_eq!(world.notes().await, Vec::<String>::new());
}

#[tokio::test]
async fn a_fork_and_a_purge_need_one_connection() {
    let world = world().await;
    let taken = leave_one_connection(world.store()).await;
    world.fork(&edge("fork", 9)).await.unwrap();
    world.purge(PARENT).await;
    assert_eq!(world.forget().await, 0);
    assert_eq!(world.shown("fork").await.len(), 9);
    world.purge("fork").await;
    assert_eq!(world.forget().await, 1);
    drop(taken);
    assert_eq!(world.all(), []);
}

/// The ledger is older than the fork, so it would not keep the fork's rows.
#[tokio::test]
async fn a_fork_without_a_hold_stops_the_deletion() {
    let world = world().await;
    world.fork(&edge("fork", 9)).await.unwrap();
    world.purge(PARENT).await;
    world
        .home_db()
        .execute("DELETE FROM core_transcript_forks", [])
        .unwrap();
    let before = world.all();
    assert_eq!(world.forget().await, 0);
    assert_eq!(world.all(), before);
}

#[tokio::test]
async fn a_crash_at_any_step_is_finished_by_the_next_pass() {
    let world = world().await;
    grow(&world);
    world.purge(PARENT).await;
    // The process stops after the first step.
    let step = |tx: &CoreTx<'_, TranscriptTables>| forget_some(tx, PARENT, 5, 10);
    let ledger = &world.home.ledger;
    assert!(!ledger.core(WriteClass::Control, step).await.unwrap());
    let left = world.ledger().1.len();
    assert_eq!(left, rows().len() + 1301 - 10);
    // Nobody takes the rest for a transcript.
    assert!(world.store().transcript(PARENT).await.is_err());

    // The next one, after the ledger and before the marks.
    world.main(
        "CREATE TRIGGER stop BEFORE DELETE ON settings
         BEGIN SELECT RAISE(ABORT, 'the process stops here'); END",
    );
    assert!(world.store().forget_purged_transcripts().await.is_err());
    assert_eq!(world.all(), []);
    assert_eq!(world.notes().await.len(), 1);
    world.main("DROP TRIGGER stop");
    assert!(world.store().marks_moved_sessions().await.unwrap());
    // At the next start no rows are left, only the mark.
    world.store().settle_transcript_marks().await.unwrap();
    assert_eq!(world.forget().await, 1);
    assert_eq!(world.notes().await, Vec::<String>::new());
    assert_eq!(world.forget().await, 0);
}

#[tokio::test]
async fn a_copy_that_never_finished_goes_too() {
    let world = world().await;
    grow(&world);
    world.main("DELETE FROM settings WHERE key LIKE 'transcript_ledger:%'");
    world
        .home_db()
        .execute("UPDATE core_transcript_sessions SET importing=1", [])
        .unwrap();
    world.purge(PARENT).await;
    assert_eq!(world.forget().await, 1);
    assert_eq!(world.all(), []);
}
