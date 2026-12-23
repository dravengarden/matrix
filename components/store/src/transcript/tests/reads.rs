//! Reading a transcript through [`crate::store::transcripts`], before and after
//! its session moves.

use std::path::Path;

use serde_json::Value;

use super::import::{Old, gate, small};
use super::{directory, open_home};
use crate::actor_ledger::Ledger;
use crate::ledger_format::TRANSCRIPTS;
use crate::store::Store;
use crate::store::transcripts::{Find, Kind, Order, Outline, Row, Transcript, Within};
use crate::transcript::import::{Handover, copy, finish, is_moved};

/// What the read interface has to say about a row without its content.
pub(super) fn labels(row: &Row) -> Outline {
    let text = |path: &str| row.payload.pointer(path).and_then(Value::as_str);
    Outline {
        seq: row.seq,
        at_ms: row.at_ms,
        event: text("/kind").map(str::to_owned),
        update: text("/update/sessionUpdate").map(str::to_owned),
        cmid: text("/cmid").map(str::to_owned),
    }
}

/// The answer to `find` that follows from all rows.
fn expected(whole: &[Row], find: &Find<'_>) -> Vec<Row> {
    let named = |row: &&Row| {
        let label = labels(row);
        let is = |kind: &Kind| match kind {
            Kind::Event(name) => label.event.as_deref() == Some(name),
            Kind::Update(name) => label.update.as_deref() == Some(name),
            Kind::Unknown => unreachable!("not asked here"),
        };
        find.range.contains(&row.seq)
            && (find.kinds.is_empty() || find.kinds.iter().any(is))
            && find
                .cmid
                .is_none_or(|cmid| label.cmid.as_deref() == Some(cmid))
    };
    let mut rows: Vec<_> = whole.iter().filter(named).cloned().collect();
    if find.order == Order::Newest {
        rows.reverse();
    }
    rows.truncate(find.limit);
    rows
}

async fn ask(rows: &mut Transcript<'_>) -> String {
    let whole = rows.find(&Find::default()).await.unwrap();
    let bounds = rows.bounds(0..u64::MAX).await.unwrap();
    assert_eq!(usize::try_from(bounds.count).unwrap(), whole.len());
    assert_eq!(bounds.first, whole.first().map(|row| row.seq));
    assert_eq!(bounds.last, whole.last().map(|row| row.seq));
    let middle = whole.get(whole.len() / 2).map_or(0, |row| row.seq);
    let cmid = whole.iter().find_map(|row| labels(row).cmid);
    let kinds = [
        Kind::Event("turn_end"),
        Kind::Update("agent_message_chunk"),
        Kind::Update("user_message_chunk"),
    ];
    for order in [Order::Oldest, Order::Newest] {
        for range in [0..u64::MAX, middle..u64::MAX, 0..middle, 3..3] {
            for kinds in [&kinds[..0], &kinds[..1], &kinds[1..2], &kinds] {
                for cmid in [None, cmid.as_deref(), Some("absent")] {
                    let find = Find {
                        range: range.clone(),
                        kinds,
                        cmid,
                        order,
                        limit: 7,
                        bytes: usize::MAX,
                    };
                    let expected = expected(&whole, &find);
                    assert_eq!(rows.find(&find).await.unwrap(), expected, "{find:?}");
                    let outline = rows.outline(&find).await.unwrap();
                    let labels: Vec<_> = expected.iter().map(labels).collect();
                    assert_eq!(outline, labels, "{find:?}");
                }
            }
        }
    }
    // In steps, some of them smaller than a row.
    let (mut steps, mut from) = (Vec::new(), 0);
    loop {
        let step = Find {
            range: from..u64::MAX,
            bytes: 300,
            ..Find::default()
        };
        let step = rows.find(&step).await.unwrap();
        let Some(last) = step.last() else { break };
        from = last.seq + 1;
        steps.extend(step);
    }
    assert_eq!(steps, whole);
    assert_eq!(rows.row(middle).await.unwrap().is_some(), !whole.is_empty());
    let anchored = rows.anchored("", 0, 100).await.unwrap();
    if let Some((key, row)) = anchored.first() {
        assert_eq!(rows.anchor(key).await.unwrap().as_ref(), Some(row));
    }
    format!("{whole:?} {anchored:?}")
}

/// Everything the interface says about a session and what its forks see of it.
pub(super) async fn answers(store: &Store, id: &str, forks: &[String]) -> Vec<String> {
    let mut all = vec![ask(&mut store.transcript(id).await.unwrap()).await];
    for fork in forks {
        let mut rows = store.forked_transcript(id, fork).await.unwrap();
        all.push(ask(&mut rows).await);
    }
    all
}

/// The rows of a [`small`] session.
const ROWS: u64 = 4;

async fn count(store: &Store, id: &str) -> anyhow::Result<u64> {
    let mut rows = store.transcript(id).await?;
    Ok(rows.bounds(0..u64::MAX).await?.count)
}

/// Another process with the same main Store.
async fn located(old: &Old, home: &Path) -> Store {
    let url = format!("sqlite://{}", old.db.path().unwrap());
    let store = Store::connect_read_only(&url, home.to_owned())
        .await
        .unwrap();
    store.locate_transcripts(home.to_owned()).await.unwrap();
    store
}

#[tokio::test]
async fn a_moved_session_is_never_read_from_its_old_rows() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    small(&old, "s").await;
    small(&old, "stays").await;
    // The mark is there, but the last commit never came.
    old.store.mark_transcript("stays", false).await.unwrap();
    assert_eq!(count(&old.store, "s").await.unwrap(), ROWS);
    let moved = finish(&old.gate, &old.store, &ledger, "s", Handover::default(), 5).await;
    assert!(moved.unwrap().is_some());

    // Without the ledger both are unavailable, and neither empty nor old.
    for id in ["s", "stays"] {
        let error = count(&old.store, id).await.unwrap_err();
        assert!(error.to_string().contains("transcript_unavailable"));
    }
    // Another ledger does not have the session.
    let other = directory();
    drop(open_home(other.path()));
    let store = located(&old, other.path()).await;
    assert!(count(&store, "s").await.is_err());
    assert_eq!(count(&store, "stays").await.unwrap(), ROWS);

    let store = located(&old, home.path()).await;
    old.db.execute("DELETE FROM events", []).unwrap();
    assert_eq!(count(&store, "s").await.unwrap(), ROWS);
    assert_eq!(count(&store, "stays").await.unwrap(), 0);
    // A main Store restored from before the move has no mark.
    let marks = "DELETE FROM settings WHERE key LIKE 'transcript_ledger:session:%'";
    assert_eq!(old.db.execute(marks, []).unwrap(), 2);
    let store = located(&old, home.path()).await;
    assert_eq!(count(&store, "s").await.unwrap(), ROWS);
}

/// The number of rows that a transaction of the main Store sees, `None` for a
/// moved session.
async fn count_in(tx: &mut sqlx::SqliteConnection, id: &str) -> Option<u64> {
    match Store::transcript_in(tx, id).await.unwrap() {
        Within::Here(mut rows) => Some(rows.bounds(0..u64::MAX).await.unwrap().count),
        Within::Moved => None,
    }
}

#[tokio::test]
async fn a_transaction_reads_its_own_rows_and_none_of_a_moved_session() {
    use sqlx::Connection as _;
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    small(&old, "s").await;
    small(&old, "stays").await;
    let url = format!("sqlite://{}", old.db.path().unwrap());
    let mut db = sqlx::SqliteConnection::connect(&url).await.unwrap();

    let mut tx = db.begin().await.unwrap();
    let last = "DELETE FROM events WHERE session_id='stays' AND seq=0";
    sqlx::query(last).execute(&mut *tx).await.unwrap();
    assert_eq!(count_in(&mut tx, "stays").await, Some(ROWS - 1));
    // The same answers as from outside, and the transaction goes on afterwards.
    let Within::Here(mut rows) = Store::transcript_in(&mut *tx, "s").await.unwrap() else {
        panic!("not moved yet");
    };
    let inside = ask(&mut rows).await;
    drop(rows);
    let outside = ask(&mut old.store.transcript("s").await.unwrap()).await;
    assert_eq!(inside, outside);
    assert_eq!(count_in(&mut tx, "stays").await, Some(ROWS - 1));
    tx.rollback().await.unwrap();
    assert_eq!(count_in(&mut db, "stays").await, Some(ROWS));

    let moved = finish(&old.gate, &old.store, &ledger, "s", Handover::default(), 5).await;
    assert!(moved.unwrap().is_some());
    assert_eq!(count_in(&mut db, "s").await, None);
    assert_eq!(count_in(&mut db, "stays").await, Some(ROWS));
}

#[tokio::test]
async fn the_marks_follow_the_ledger_at_start() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    for id in ["restored", "crashed", "never", "elsewhere"] {
        small(&old, id).await;
    }
    for id in ["restored", "crashed"] {
        let moved = finish(&old.gate, &old.store, &ledger, id, Handover::default(), 5).await;
        assert!(moved.unwrap().is_some());
    }
    old.store.unmark_transcript("restored").await.unwrap();
    old.store.mark_transcript("crashed", false).await.unwrap();
    old.store.mark_transcript("never", false).await.unwrap();
    old.store.mark_transcript("elsewhere", true).await.unwrap();
    let located = old.store.locate_transcripts(home.path().to_owned());
    located.await.unwrap();
    for _ in 0..2 {
        old.store.settle_transcript_marks().await.unwrap();
        let marks = "SELECT substr(key,27)||'='||value FROM settings
            WHERE key LIKE 'transcript_ledger:session:%' ORDER BY key";
        let mut marks = old.db.prepare(marks).unwrap();
        let marks = marks.query_map([], |row| row.get(0)).unwrap();
        let marks: Vec<String> = marks.collect::<Result<_, _>>().unwrap();
        let moved = ["crashed", "elsewhere", "restored"];
        assert_eq!(marks, moved.map(|id| format!("{id}=\"moved\"")));
    }
    assert_eq!(count(&old.store, "never").await.unwrap(), ROWS);
    assert!(count(&old.store, "elsewhere").await.is_err());
}

/// A move that fails before its commit leaves no mark behind.
#[tokio::test]
async fn a_failed_move_keeps_the_session_readable() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    small(&old, "s").await;
    let handover = Handover {
        open_rows: vec![(99, crate::persistence::blocks::OpenKind::Tool)],
        ..Handover::default()
    };
    let moved = finish(&old.gate, &old.store, &ledger, "s", handover, 5).await;
    assert!(moved.is_err(), "the Hub names a row that is not there");
    assert_eq!(count(&old.store, "s").await.unwrap(), ROWS);
}

#[tokio::test]
async fn a_session_that_used_claude_code_does_not_move() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    let gate = gate(home.path(), TRANSCRIPTS);
    small(&old, "now").await;
    small(&old, "before").await;
    let set = "UPDATE sessions SET provider='claude-code' WHERE id='now'";
    assert_eq!(old.db.execute(set, []).unwrap(), 1);
    let earlier = "UPDATE session_agents SET provider='claude-code' WHERE session_id='before'";
    assert_eq!(old.db.execute(earlier, []).unwrap(), 1);
    for id in ["now", "before"] {
        let copied = copy(&gate, &old.store, &ledger, id).await.unwrap_err();
        assert!(copied.to_string().contains("transcript_stays"));
        let moved = finish(&gate, &old.store, &ledger, id, Handover::default(), 5).await;
        assert!(moved.unwrap_err().to_string().contains("transcript_stays"));
        assert!(!ledger.read(|db| is_moved(db, id)).unwrap());
        assert_eq!(count(&old.store, id).await.unwrap(), ROWS);
    }
}
