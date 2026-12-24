//! New forks of a session whose rows the ledger keeps, and a crash between the
//! two databases at every place.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::json;

use super::import::Old;
use super::lineage::{NEXT, PARENT, edge, rows};
use crate::model::Envelope;
use crate::store::fixtures::{TranscriptHome, session};
use crate::store::{LineageEdge, Store};
use crate::transcript::writer::Change;

pub(super) struct World {
    pub(super) old: Old,
    pub(super) home: TranscriptHome,
}

/// The parent has moved without a fork, and its first 20 rows are frozen.
pub(super) async fn world() -> World {
    let old = Old::new().await;
    let home = TranscriptHome::new(&old.store).await;
    for id in [PARENT, "fork", "second", "stranger"] {
        old.store.insert_session(&session(id)).await.unwrap();
    }
    let next = HashMap::from([(PARENT.to_owned(), NEXT)]);
    old.store.upsert_event_batch(&rows(), &next).await.unwrap();
    home.take(&old.store, PARENT, &[]).await;
    // The old copy must not be read or archived.
    old.db.execute("DELETE FROM events", []).unwrap();
    assert!(home.change(PARENT, Change::Freeze { before_seq: 20 }).await);
    World { old, home }
}

impl World {
    pub(super) fn store(&self) -> &Store {
        &self.old.store
    }

    pub(super) async fn fork(&self, edge: &LineageEdge) -> anyhow::Result<()> {
        self.store().upsert_lineage_edge(edge).await
    }

    pub(super) fn holds(&self) -> Vec<String> {
        let holds = "SELECT session_id || ' for ' || fork_id, from_seq || '..' || before_seq \
                     FROM core_transcript_forks ORDER BY 1";
        let holds = self.home.pairs(holds).into_iter();
        holds.map(|(who, what)| format!("{who} {what}")).collect()
    }

    /// Every row and hold that the ledger has.
    pub(super) fn ledger(&self) -> (Vec<String>, Vec<(String, String)>) {
        let rows = "SELECT session_id || ' ' || seq, coalesce(payload, object) \
                    FROM core_transcript_rows ORDER BY session_id, seq";
        (self.holds(), self.home.pairs(rows))
    }

    /// The rows that a fork shows of the parent, through whatever it was forked
    /// from.
    pub(super) async fn shown(&self, fork: &str) -> Vec<u64> {
        let above = self.store().child_display_lineage(fork).await.unwrap();
        let mut hops = above.hops.into_iter();
        let hop = hops.find(|hop| hop.parent_session_id == PARENT);
        let page = self
            .store()
            .lineage_history_page(&hop.unwrap(), u64::MAX, 100)
            .await;
        page.unwrap().events.iter().map(|row| row.seq).collect()
    }

    /// Both halves of a Clear of the parent. Returns where the new one begins.
    async fn clear_main(&self) -> u64 {
        let cleared = self
            .store()
            .clear_conversation(PARENT, 0, None, None, None)
            .await;
        cleared.unwrap();
        let from = self.store().pending_clear(PARENT).await.unwrap();
        assert_eq!(from, Some(NEXT));
        NEXT
    }

    async fn clear(&self) {
        let from = self.clear_main().await;
        assert!(self.home.change(PARENT, Change::Clear { from }).await);
        self.store().finish_clear(PARENT, from).await.unwrap();
    }

    async fn segments(&self) -> usize {
        let segments = "SELECT segment_id FROM archived_lineage_segments";
        self.store().texts(segments).await.len()
    }
}

fn fork_of(parent: &str, fork: &str, before_seq: u64) -> LineageEdge {
    LineageEdge {
        parent_session_id: parent.into(),
        ..edge(fork, before_seq)
    }
}

/// Stand in the way of a write to the main Store.
fn refuse(old: &Old, operation: &str) {
    let trigger = format!(
        "CREATE TRIGGER stop BEFORE {operation} ON session_lineage_edges \
         BEGIN SELECT RAISE(ABORT, 'the process stops here'); END"
    );
    old.db.execute_batch(&trigger).unwrap();
}

fn go_on(old: &Old) {
    old.db.execute_batch("DROP TRIGGER stop").unwrap();
}

#[tokio::test]
async fn a_fork_and_a_fork_of_it_keep_their_rows_over_a_clear_and_a_deletion() {
    let world = world().await;
    world.fork(&edge("fork", 9)).await.unwrap();
    let own = Envelope {
        session_id: "fork".into(),
        seq: 0,
        event: serde_json::from_value(json!({"kind": "turn_end", "stop_reason": "end_turn"}))
            .unwrap(),
        cmid: None,
    };
    let next = HashMap::from([("fork".to_owned(), 1)]);
    let stored = world.store().upsert_event_batch(&[own], &next).await;
    stored.unwrap();
    world.fork(&fork_of("fork", "second", 1)).await.unwrap();
    let both = ["parent for fork 0..9", "parent for second 0..9"];
    assert_eq!(world.holds(), both);
    let beginning: Vec<u64> = (0..9).collect();
    for fork in ["fork", "second"] {
        assert_eq!(world.shown(fork).await, beginning, "{fork}");
    }

    world.clear().await;
    assert_eq!(world.holds(), both);
    // The fork still shows the cleared rows, so a new fork of it does too.
    world.fork(&fork_of("fork", "stranger", 1)).await.unwrap();
    // The parent itself has no such rows any more.
    assert!(world.fork(&edge("late", 9)).await.is_err());
    world.store().delete_lineage_edge("fork").await.unwrap();
    assert_eq!(
        world.holds(),
        ["parent for second 0..9", "parent for stranger 0..9"]
    );
    world.store().delete_session(PARENT).await.unwrap();
    for fork in ["second", "stranger"] {
        assert_eq!(world.shown(fork).await, beginning, "{fork}");
    }
    assert_eq!(world.segments().await, 0, "no archive of old rows");

    // The last one takes the rows along.
    world.store().delete_lineage_edge("second").await.unwrap();
    assert_eq!(world.ledger().1.len(), 9);
    world.store().delete_lineage_edge("stranger").await.unwrap();
    assert_eq!(world.ledger(), (Vec::new(), Vec::new()));
}

#[tokio::test]
async fn a_crash_before_the_fork_is_recorded_leaves_nothing() {
    let world = world().await;
    let before = world.ledger();
    refuse(&world.old, "INSERT");
    assert!(world.fork(&edge("fork", 9)).await.is_err());
    assert_eq!(world.holds(), ["parent for fork 0..9"], "held first");
    assert!(
        world.store().lineage_edge("fork").await.unwrap().is_none(),
        "and not recorded"
    );
    go_on(&world.old);
    // The next start, which stops again behind the release.
    assert_eq!(world.store().settle_fork_holds(None).await.unwrap(), 1);
    assert_eq!(world.ledger(), before);
    assert_eq!(world.store().settle_fork_holds(None).await.unwrap(), 0);
    assert_eq!(world.ledger(), before);

    // The same fork again, also over a hold that is still there.
    refuse(&world.old, "INSERT");
    assert!(world.fork(&edge("fork", 9)).await.is_err());
    go_on(&world.old);
    for _ in 0..2 {
        world.fork(&edge("fork", 9)).await.unwrap();
        assert_eq!(world.holds(), ["parent for fork 0..9"]);
    }
    // A recorded fork keeps its rows at every start.
    assert_eq!(world.store().settle_fork_holds(None).await.unwrap(), 0);
    assert_eq!(world.shown("fork").await.len(), 9);
}

#[tokio::test]
async fn a_crash_after_a_fork_is_forgotten_leaves_nothing() {
    let world = world().await;
    let before = world.ledger();
    world.fork(&edge("fork", 9)).await.unwrap();
    world.fork(&edge("second", 6)).await.unwrap();
    // The process stops between the two databases.
    let forget = "DELETE FROM session_lineage_edges WHERE child_session_id = 'fork'";
    world.old.db.execute(forget, []).unwrap();
    assert_eq!(world.holds().len(), 2);
    for released in [1, 0, 0] {
        let settled = world.store().settle_fork_holds(None).await;
        assert_eq!(settled.unwrap(), released);
        assert_eq!(world.holds(), ["parent for second 0..6"]);
    }
    assert_eq!(world.shown("second").await.len(), 6);
    // If the main Store does not forget a fork, its rows stay.
    refuse(&world.old, "DELETE");
    assert!(world.store().delete_lineage_edge("second").await.is_err());
    assert_eq!(world.holds(), ["parent for second 0..6"]);
    go_on(&world.old);
    assert!(world.store().delete_lineage_edge("second").await.unwrap());
    assert_eq!(world.ledger(), before);
}

#[tokio::test]
async fn a_fork_needs_frozen_rows_and_no_clear_on_its_way() {
    let world = world().await;
    let before = world.ledger();
    // Row 20 is frozen, 21 is not: it could still change under the fork.
    let refused = world.fork(&edge("fork", 21)).await.unwrap_err();
    assert!(format!("{refused:#}").contains("does not have the rows"));
    world.clear_main().await;
    let refused = world.fork(&edge("fork", 9)).await.unwrap_err();
    assert!(format!("{refused:#}").contains("being cleared"));
    assert_eq!(world.ledger(), before);
    let recorded = world.store().lineage_edge("fork").await.unwrap();
    assert!(recorded.is_none());
}

/// Its readers see nothing old before the ledger follows, whatever is repeated.
#[tokio::test]
async fn a_clear_hides_the_rows_at_once_and_can_be_repeated() {
    let world = world().await;
    let store = world.store();
    world.fork(&edge("fork", 9)).await.unwrap();
    let empty = async || {
        let page = store.history_page(PARENT, u64::MAX, 100).await.unwrap();
        assert!(page.0.is_empty(), "{:?}", page.0);
        let tail = store.load_restore_tail(PARENT, 100).await.unwrap();
        assert!(tail.events.is_empty(), "{:?}", tail.events);
    };
    let page = store.history_page(PARENT, u64::MAX, 100).await.unwrap();
    assert!(!page.0.is_empty());
    let from = world.clear_main().await;
    empty().await;
    assert_eq!(world.ledger().1.len(), rows().len(), "still there");
    assert_eq!(world.shown("fork").await.len(), 9);
    assert_eq!(store.pending_clears().await.unwrap(), [PARENT]);

    assert!(world.home.change(PARENT, Change::Clear { from }).await);
    empty().await;
    let cleared = world.ledger();
    assert_eq!(cleared.1.len(), 9, "only what the fork shows");
    // A crash before the note goes, so the start does it again.
    assert!(!world.home.change(PARENT, Change::Clear { from }).await);
    for _ in 0..2 {
        store.finish_clear(PARENT, from).await.unwrap();
        assert_eq!(store.pending_clear(PARENT).await.unwrap(), None);
    }
    assert_eq!(world.ledger(), cleared);
    empty().await;
    // The new conversation goes on behind it.
    let mut first = rows().remove(0);
    first.seq = from;
    world.home.append(PARENT, vec![first]).await;
    let page = store.history_page(PARENT, u64::MAX, 100).await.unwrap();
    assert_eq!(page.0.len(), 1);
    // The end of an earlier Clear does not end a later one.
    store
        .clear_conversation(PARENT, 0, None, None, None)
        .await
        .unwrap();
    let noted = store.pending_clear(PARENT).await.unwrap();
    store
        .finish_clear(PARENT, noted.unwrap() + 1)
        .await
        .unwrap();
    assert_eq!(store.pending_clear(PARENT).await.unwrap(), noted);
}

#[tokio::test]
async fn whatever_ends_a_fork_gives_its_rows_up() {
    let world = world().await;
    let (store, before) = (world.store(), world.ledger());
    let released = async |what: &str| {
        for _ in 0..500 {
            if world.holds().is_empty() {
                assert_eq!(world.ledger(), before, "{what}");
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("still held: {what}");
    };
    world.fork(&edge("fork", 9)).await.unwrap();
    let (key, receipt) = (
        "session_context:parent",
        json!({"delivery": {"state": "cancelled"}}),
    );
    let cancelled = store.commit_handoff_cancellation("fork", &[], key, &receipt);
    assert!(cancelled.await.unwrap());
    released("a cancelled fork").await;

    world.fork(&edge("second", 9)).await.unwrap();
    let cleared = store.clear_conversation("second", 0, None, None, None);
    cleared.await.unwrap();
    released("a cleared fork").await;

    world.fork(&edge("stranger", 9)).await.unwrap();
    store.delete_session("stranger").await.unwrap();
    assert_eq!(world.holds().len(), 1, "it can still come back");
    let long_ago = "UPDATE sessions SET deleted_at_ms = 1 WHERE id = 'stranger'";
    world.old.db.execute(long_ago, []).unwrap();
    assert_eq!(store.purge_deleted(1).await.unwrap(), 1);
    released("a purged fork").await;
}
