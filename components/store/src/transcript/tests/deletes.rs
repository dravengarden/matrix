//! A clear or purge of a session that has moved: what it leaves behind, and that
//! a transcript that cannot be read keeps everything.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::import::Old;
use super::{directory, open_home};
use crate::actor_ledger::Ledger;
use crate::model::Envelope;
use crate::store::Store;
use crate::store::eval_facts::EvalsMode;
use crate::store::fixtures::SqliteWriteLatch;
use crate::store::native_conversation_purges::NativeConversationPurgeClaim;
use crate::transcript::import::{Handover, finish};
use crate::transcript::record::{Commit, RowWrite, SessionCommit, TranscriptRecord as _};
use crate::transcript_anchors::{SUBAGENT_PREFIX, SUBAGENT_UPDATE};

const ACCOUNT: &str = "7d1f6a7e-0d3c-4a50-9d57-0f8c5b0c8a11";
const CHILD: &str = "0b9c1f7a-5a2e-4b8e-8f63-6d1a5f3f2c01";
const OTHER: &str = "0b9c1f7a-5a2e-4b8e-8f63-6d1a5f3f2c02";
const LEASE_MS: i64 = 60_000;

fn row(id: &str, seq: u64, event: Value) -> Envelope {
    Envelope {
        session_id: id.into(),
        seq,
        event: serde_json::from_value(event).unwrap(),
        cmid: None,
    }
}

/// A session with one turn, in which it had a child.
async fn session(old: &Old, id: &str, child: &str) {
    let mut meta = crate::store::fixtures::session(id);
    meta.provider = "antigravity".into();
    meta.provider_account_id = ACCOUNT.to_owned().try_into().unwrap();
    old.store.insert_session(&meta).await.unwrap();
    let update = |seq, update: Value| row(id, seq, json!({"kind": "update", "update": update}));
    let text = json!({"type": "text", "text": "hello"});
    let rows = [
        update(
            0,
            json!({"sessionUpdate": "user_message_chunk", "content": text}),
        ),
        update(
            1,
            json!({"sessionUpdate": SUBAGENT_UPDATE, "sessionId": child}),
        ),
        row(
            id,
            2,
            json!({"kind": "turn_end", "stop_reason": "end_turn"}),
        ),
    ];
    let next = HashMap::from([(id.to_owned(), 3)]);
    old.store.upsert_event_batch(&rows, &next).await.unwrap();
}

/// Its old rows go, so that nobody can answer from them.
async fn move_out(old: &Old, ledger: &Ledger, id: &str) {
    let gate = old.gate.clone().moving(&["codex", "antigravity"]);
    let moved = finish(&gate, &old.store, ledger, id, Handover::default(), 5).await;
    assert!(moved.unwrap().is_some());
    for table in ["events", "transcript_anchors", "turn_cache_facts"] {
        let sql = format!("DELETE FROM {table} WHERE session_id = ?");
        old.db.execute(&sql, [id]).unwrap();
    }
}

fn count(old: &Old, sql: &str) -> i64 {
    old.db.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// The children to purge, and from which session.
async fn enqueued(store: &Store) -> Vec<(String, String)> {
    let due = store.list_due_native_conversation_purges(i64::MAX, 32);
    let due = due.await.unwrap().into_iter();
    due.map(|row| (row.source_session_id, row.native_conversation_id))
        .collect()
}

#[tokio::test]
async fn a_clear_keeps_the_facts_and_children_of_a_moved_session() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    old.store.set_evals_mode(EvalsMode::Monitor);
    session(&old, "s", CHILD).await;
    move_out(&old, &ledger, "s").await;

    let facts = "SELECT count(*) FROM turn_cache_facts";
    let error = old.store.clear_events("s", 100).await.unwrap_err();
    assert!(format!("{error:#}").contains("transcript_unavailable"));
    assert_eq!(enqueued(&old.store).await, []);

    let root = home.path().to_owned();
    old.store.locate_transcripts(root).await.unwrap();
    old.store.clear_events("s", 100).await.unwrap();
    assert_eq!(count(&old, facts), 1);
    let child = ("s".to_owned(), CHILD.to_owned());
    assert_eq!(enqueued(&old.store).await, [child]);
}

#[tokio::test]
async fn a_purge_skips_only_the_session_that_cannot_be_read() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    session(&old, "here", OTHER).await;
    session(&old, "moved", CHILD).await;
    move_out(&old, &ledger, "moved").await;
    old.db
        .execute("UPDATE sessions SET deleted_at_ms = 1", [])
        .unwrap();

    assert_eq!(old.store.purge_deleted(1).await.unwrap(), 1);
    let left = "SELECT count(*) FROM sessions WHERE id = 'moved'";
    assert_eq!(count(&old, left), 1);
    let other = ("here".to_owned(), OTHER.to_owned());
    assert_eq!(enqueued(&old.store).await, std::slice::from_ref(&other));

    let root = home.path().to_owned();
    old.store.locate_transcripts(root).await.unwrap();
    assert_eq!(old.store.purge_deleted(1).await.unwrap(), 1);
    assert_eq!(count(&old, left), 0);
    let mut both = enqueued(&old.store).await;
    both.sort();
    assert_eq!(both, [other, ("moved".to_owned(), CHILD.to_owned())]);
    let facts = "SELECT count(*) FROM turn_cache_facts WHERE session_id = 'moved'";
    assert_eq!(count(&old, facts), 1);
}

/// The same number, as another process reads it beside the Controller.
async fn beside(old: &Old, home: &std::path::Path) -> anyhow::Result<usize> {
    let main = old.db.path().unwrap();
    let artifacts = std::path::Path::new(main).with_file_name("images");
    let store = Store::connect_read_only(&format!("sqlite://{main}"), artifacts).await?;
    store.locate_transcripts(home.to_owned()).await?;
    store.moved_turns_without_facts(0, i64::MAX).await
}

#[tokio::test]
async fn the_store_knows_which_turns_of_moved_sessions_lack_their_facts() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    session(&old, "here", OTHER).await;
    session(&old, "moved", CHILD).await;
    let missing = async |since, until| old.store.moved_turns_without_facts(since, until).await;
    const END: i64 = i64::MAX;
    assert_eq!(missing(0, END).await.unwrap(), 0, "nothing has moved");
    let empty = directory();
    let elsewhere = beside(&old, empty.path()).await;
    assert_eq!(elsewhere.unwrap(), 0, "no ledger, and no mark");

    move_out(&old, &ledger, "moved").await;
    assert!(missing(0, END).await.is_err(), "unknown, not zero");
    assert!(beside(&old, empty.path()).await.is_err());
    std::fs::write(empty.path().join("home.sqlite3"), "no database at all").unwrap();
    assert!(beside(&old, empty.path()).await.is_err());
    assert_eq!(beside(&old, home.path()).await.unwrap(), 1);

    let root = home.path().to_owned();
    old.store.locate_transcripts(root).await.unwrap();
    assert_eq!(missing(0, END).await.unwrap(), 1);
    let ended = "SELECT created_at_ms FROM core_transcript_rows WHERE event_kind = 'turn_end'";
    let ledger_file = rusqlite::Connection::open(home.path().join("home.sqlite3")).unwrap();
    let ended: i64 = ledger_file.query_row(ended, [], |row| row.get(0)).unwrap();
    for (since, until, count) in [(ended, ended + 1, 1), (0, ended, 0), (ended + 1, END, 0)] {
        assert_eq!(missing(since, until).await.unwrap(), count);
    }

    let stored = old.store.project_turn_end("moved", 2, false).await;
    assert!(stored.unwrap());
    assert_eq!(missing(0, END).await.unwrap(), 0);
    assert_eq!(beside(&old, home.path()).await.unwrap(), 0);
}

/// Let a purge of `child` begin. The state, and the detail of a kept one.
async fn claim(old: &Old, child: &str) -> (String, Option<String>) {
    old.db
        .execute(
            "INSERT OR REPLACE INTO native_conversation_purges (operation_id, machine_id,
                 provider_id, account_id, source_session_id, native_conversation_id, state,
                 attempts, next_attempt_at_ms, created_at_ms, updated_at_ms)
             SELECT 'purge', machine_id, 'antigravity', ?1, 'gone', ?2, 'pending', 0, 0, 0, 0
             FROM sessions WHERE id = 's'",
            [ACCOUNT, child],
        )
        .unwrap();
    let store = &old.store;
    let claim = store.claim_native_conversation_purge("purge", 1_000, LEASE_MS);
    let claim = claim.await.unwrap();
    let state = "SELECT state FROM native_conversation_purges";
    let state: String = old.db.query_row(state, [], |row| row.get(0)).unwrap();
    match claim {
        NativeConversationPurgeClaim::Claimed { .. } => (state, None),
        NativeConversationPurgeClaim::Deferred { detail, .. } => (state, Some(detail)),
        NativeConversationPurgeClaim::AlreadyClaimedOrSettled => panic!("nothing to claim"),
    }
}

#[tokio::test]
async fn a_conversation_that_a_moved_session_may_name_is_kept() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    session(&old, "s", CHILD).await;
    session(&old, "late", CHILD).await;
    move_out(&old, &ledger, "s").await;
    // The old rows of a session with this mark are not searched.
    old.store.backfill_subagent_anchors("late").await.unwrap();
    old.db
        .execute(
            "DELETE FROM transcript_anchors WHERE session_id = 'late'
                 AND anchor_key != 'backfill:v1'",
            [],
        )
        .unwrap();

    for child in [CHILD, OTHER] {
        let (state, detail) = claim(&old, child).await;
        assert_eq!(state, "deferred");
        assert!(detail.unwrap().contains("cannot be read"));
    }
    let root = home.path().to_owned();
    old.store.locate_transcripts(root).await.unwrap();
    let (state, detail) = claim(&old, CHILD).await;
    assert_eq!(state, "deferred");
    assert!(detail.unwrap().contains("referenced by"));
    assert_eq!(claim(&old, OTHER).await, ("purging".into(), None));

    // A session moves after the transaction of the claim looked at it.
    let latch = SqliteWriteLatch::new("native_conversation_purges::committed");
    let meanwhile = async {
        latch.reached().await;
        old.store.mark_transcript("late", true).await.unwrap();
        latch.release();
    };
    let (claimed, ()) = tokio::join!(latch.scope(claim(&old, OTHER)), meanwhile);
    assert_eq!(claimed.0, "deferred");
    assert!(claimed.1.unwrap().contains("cannot be read"));
}

const THIRD: &str = "0b9c1f7a-5a2e-4b8e-8f63-6d1a5f3f2c03";

/// Three sessions, two of them in the ledger, which name no `OTHER` yet.
async fn moved_sessions() -> (Old, tempfile::TempDir, Ledger) {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    for id in ["s", "t", "late"] {
        session(&old, id, CHILD).await;
    }
    move_out(&old, &ledger, "s").await;
    move_out(&old, &ledger, "t").await;
    let root = home.path().to_owned();
    old.store.locate_transcripts(root).await.unwrap();
    old.store.settle_transcript_marks().await.unwrap();
    (old, home, ledger)
}

/// One more row of a moved session, about a child.
fn names(ledger: &mut Ledger, id: &str, child: &str) {
    let stored = ledger.load(id).unwrap().unwrap();
    let seq = stored.next_seq;
    let update = json!({"sessionUpdate": SUBAGENT_UPDATE, "sessionId": child});
    let commit = Commit {
        at_ms: 1,
        bytes: 0,
        sessions: vec![SessionCommit {
            session_id: id.to_owned(),
            cleared_before: None,
            continues: Some(seq),
            next_seq: seq + 1,
            freeze_floor: 0,
            projection: stored.projection,
            forks: Vec::new(),
            rows: vec![RowWrite {
                seq,
                payload: Some(json!({"kind": "update", "update": update})),
                open: None,
                anchor_key: Some(format!("{SUBAGENT_PREFIX}{child}")),
                consumed: None,
            }],
            positions: Vec::new(),
            skipped: Vec::new(),
            decisions: Vec::new(),
            ops: Vec::new(),
        }],
        incidents: Vec::new(),
    };
    ledger.commit(&commit).unwrap();
}

fn kept(claimed: (String, Option<String>), why: &str) {
    assert_eq!(claimed.0, "deferred");
    assert!(claimed.1.unwrap().contains(why));
}

/// The claims of a batch read each moved session once.
#[tokio::test]
async fn a_batch_of_purges_reads_an_unchanged_session_once() {
    let (old, home, _ledger) = moved_sessions().await;
    let gone = ("purging".to_owned(), None);
    assert_eq!(claim(&old, OTHER).await, gone);
    // Nobody writes like this: the state stays the same, so only a read shows it.
    let ledger = rusqlite::Connection::open(home.path().join("home.sqlite3")).unwrap();
    let swap = "UPDATE core_transcript_rows SET payload = replace(payload, ?1, ?2),
                    anchor_key = replace(anchor_key, ?1, ?2) WHERE session_id = 's'";
    assert!(ledger.execute(swap, [CHILD, OTHER]).unwrap() > 0);
    assert_eq!(claim(&old, OTHER).await, gone);
    // The next batch reads again.
    old.store.forget_named_children().await;
    kept(claim(&old, OTHER).await, "referenced by");
}

/// What changes after the read of the batch holds the purge.
#[tokio::test]
async fn a_change_after_the_read_of_a_batch_holds_the_purge() {
    let (old, home, mut ledger) = moved_sessions().await;
    let gone = ("purging".to_owned(), None);
    assert_eq!(claim(&old, OTHER).await, gone);
    assert_eq!(claim(&old, THIRD).await, gone);

    // A moved session names it between two claims.
    names(&mut ledger, "t", OTHER);
    kept(claim(&old, OTHER).await, "referenced by");
    assert_eq!(claim(&old, THIRD).await, gone);

    // And in the middle of a claim, after the transaction that looked at it.
    let latch = SqliteWriteLatch::new("native_conversation_purges::committed");
    let meanwhile = async {
        latch.reached().await;
        names(&mut ledger, "s", THIRD);
        latch.release();
    };
    let (claimed, ()) = tokio::join!(latch.scope(claim(&old, THIRD)), meanwhile);
    kept(claimed, "referenced by");

    // The ledger cannot be read any more, although all of it was read before.
    let file = rusqlite::Connection::open(home.path().join("home.sqlite3")).unwrap();
    let away = "ALTER TABLE core_transcript_sessions RENAME TO away";
    file.execute_batch(away).unwrap();
    for child in [OTHER, THIRD, ACCOUNT] {
        kept(claim(&old, child).await, "cannot be read");
    }
}

/// A session that moves while a batch runs takes the names with it.
#[tokio::test]
async fn a_session_that_moves_during_a_batch_holds_the_purge() {
    let (old, _home, ledger) = moved_sessions().await;
    let update = json!({"sessionUpdate": SUBAGENT_UPDATE, "sessionId": OTHER});
    let named = row("late", 3, json!({"kind": "update", "update": update}));
    let gone = ("purging".to_owned(), None);
    // Not of `OTHER`: nobody can name a conversation while it is purged.
    assert_eq!(claim(&old, THIRD).await, gone);

    // It names the conversation and moves between two claims.
    let next = HashMap::from([("late".to_owned(), 4)]);
    old.store.upsert_event_batch(&[named], &next).await.unwrap();
    move_out(&old, &ledger, "late").await;
    kept(claim(&old, OTHER).await, "referenced by");
    assert_eq!(claim(&old, THIRD).await, gone);
}
