//! The owner deletes a moved session that no start can bring back.

use super::Controller as _;
use super::moved_session::{MOVED, OTHER, Scene, owner, until};
use crate::actor_ledger::Connection;
use crate::server::{broken_session, session_trash};

impl Scene {
    async fn delete(&self) -> Result<(), String> {
        broken_session::delete(self.controller.state(), MOVED, true).await
    }

    fn ledger(&self, sql: &str) {
        let db = Connection::open(self.home.path().join("home.sqlite3")).unwrap();
        db.pragma_update(None, "foreign_keys", false).unwrap();
        db.execute_batch(sql).unwrap();
    }

    /// The deletions that the main Store has, and the notes about them.
    async fn deleted(&self) -> Vec<String> {
        let deleted = "SELECT id FROM sessions WHERE deleted_at_ms IS NOT NULL";
        self.controller.store().texts(deleted).await
    }

    /// About single sessions. That the ledger names images is noted for good.
    async fn notes(&self) -> Vec<String> {
        let notes = "SELECT key FROM settings WHERE key LIKE 'transcript_ledger:%:%' ORDER BY key";
        self.controller.store().texts(notes).await
    }

    /// It is gone from both databases after the retention, and nothing was sent
    /// or started for it since `before`.
    async fn goes_for_good(self, before: (usize, usize)) {
        until("it is deleted", async || self.deleted().await == [MOVED]).await;
        // Also for a Controller that starts now.
        let scene = self.crash().await;
        assert!(scene.controller.hub().session_info(MOVED).is_none());
        let store = scene.controller.store();
        let kept = store.purge_deleted(3).await.unwrap();
        assert_eq!(kept, 0, "the retention still holds");
        let path = store.texts("SELECT file FROM pragma_database_list").await;
        let main = Connection::open(&path[0]).unwrap();
        let long_ago = "UPDATE sessions SET deleted_at_ms=1 WHERE id='moved'";
        assert_eq!(main.execute(long_ago, []).unwrap(), 1);
        assert_eq!(store.purge_deleted(3).await.unwrap(), 1);
        store.forget_purged_transcripts().await.unwrap();
        let left = "SELECT session_id, '' FROM core_transcript_sessions";
        assert_eq!(scene.home.pairs(left), []);
        assert_eq!(scene.notes().await, Vec::<String>::new());

        let machine = &scene.machine;
        assert_eq!((machine.settled().await.len(), machine.launches()), before);
        // The other session goes on.
        scene.controller.submit(OTHER, "beside", "beside").await;
        assert!(machine.wait_for(before.0 + 1).await);
        assert_eq!(machine.settled().await.len(), before.0 + 1);
    }

    async fn sent(&self) -> (usize, usize) {
        (self.machine.settled().await.len(), self.machine.launches())
    }
}

/// Its output has a gap, which every start finds again.
#[tokio::test]
async fn a_session_that_a_restart_holds_again_can_be_given_up() {
    let mut scene = Scene::new().await;
    let refused = scene.delete().await.unwrap_err();
    assert!(refused.contains("not broken"), "{refused}");
    scene.machine.hold_events(true);
    scene.machine.say(MOVED, "a", "lost");
    scene.machine.lose_last_event(MOVED);
    scene.machine.hold_events(false);
    scene.machine.say(MOVED, "b", "later");
    let hub = scene.controller.hub();
    until("the gap is seen", async || hub.output_is_held(MOVED)).await;
    let before = scene.sent().await;
    let refused = scene.delete().await.unwrap_err();
    assert!(refused.contains("restart"), "{refused}");
    let held = "transcript_ledger:held:moved".to_owned();
    until("the hold is noted", async || {
        scene.notes().await.contains(&held)
    })
    .await;

    scene = scene.crash().await;
    let hub = scene.controller.hub();
    until("the gap is seen again", async || hub.output_is_held(MOVED)).await;
    // Nobody else may delete it, and nothing has changed by asking.
    let unconfirmed = broken_session::delete(scene.controller.state(), MOVED, false).await;
    assert!(unconfirmed.unwrap_err().contains("confirm"));
    assert!(session_trash::delete_now(scene.controller.state(), MOVED).is_err());
    assert!(hub.session_info(MOVED).is_some());
    assert_eq!(scene.deleted().await, Vec::<String>::new());

    scene.delete().await.unwrap();
    assert!(hub.session_info(MOVED).is_none());
    scene.goes_for_good(before).await;
}

/// The ledger works and has lost this session, which is in the Trash.
#[tokio::test]
async fn a_session_that_the_ledger_lost_can_be_given_up() {
    let mut scene = Scene::new().await;
    let (owner, moved) = (owner(), [MOVED.to_owned()]);
    let trash = session_trash::trash(scene.controller.state(), &owner, &[], &moved);
    trash.await.unwrap();
    let before = scene.sent().await;
    scene.ledger("DELETE FROM core_transcript_sessions WHERE session_id='moved'");
    scene = scene.crash().await;
    let (hub, state) = (scene.controller.hub(), scene.controller.state());
    assert!(hub.history_unavailable(MOVED).is_some());
    assert!(session_trash::delete_now(state, MOVED).is_err());
    let years = chrono::Utc::now().timestamp_millis() + 100_000_000_000;
    session_trash::retention_pass(state, years).await;
    assert!(hub.session_info(MOVED).is_some(), "not even the retention");
    assert_eq!(scene.deleted().await, Vec::<String>::new());

    // While the whole ledger is away, nobody can tell which session is lost.
    let table = "core_transcript_sessions";
    scene.ledger(&format!("ALTER TABLE {table} RENAME TO away"));
    let refused = scene.delete().await.unwrap_err();
    assert!(refused.contains("repair the ledger"), "{refused}");
    scene.ledger(&format!("ALTER TABLE away RENAME TO {table}"));

    // A confirmation counts for one deletion, not for a later one.
    let store = scene.controller.store();
    store.note_abandoned(MOVED).await.unwrap();
    scene = scene.crash().await;
    let marks = ["transcript_ledger:session:moved"];
    assert_eq!(scene.notes().await, marks);

    scene.delete().await.unwrap();
    assert_eq!(scene.notes().await.len(), 2);
    scene.goes_for_good(before).await;
}

/// It was only away for a while.
#[tokio::test]
async fn a_session_that_can_be_read_again_is_not_given_up() {
    let mut scene = Scene::new().await;
    let table = "core_transcript_rows";
    scene.ledger(&format!("ALTER TABLE {table} RENAME TO away"));
    scene = scene.crash().await;
    let hub = scene.controller.hub();
    assert!(hub.history_unavailable(MOVED).is_some());
    scene.ledger(&format!("ALTER TABLE away RENAME TO {table}"));
    let refused = scene.delete().await.unwrap_err();
    assert!(
        refused.contains("read again") || refused.contains("not broken"),
        "{refused}"
    );
    assert_eq!(scene.deleted().await, Vec::<String>::new());
    until("it goes on", async || {
        hub.history_unavailable(MOVED).is_none()
    })
    .await;
    assert_eq!(scene.notes().await, ["transcript_ledger:session:moved"]);
}
