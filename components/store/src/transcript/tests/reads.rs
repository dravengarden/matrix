//! Reading a transcript through [`crate::store::transcripts`], before and after
//! its session moves.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};

use super::import::{Old, gate, small};
use super::{directory, open_home, text};
use crate::actor_ledger::Ledger;
use crate::ledger_format::TRANSCRIPTS;
use crate::model::Envelope;
use crate::store::fixtures::{TestPool, leave_one_connection, session};
use crate::store::transcript_source::{ANTHROPIC, MOVABLE};
use crate::store::transcripts::{Find, Kind, Order, Outline, Row, Transcript, Within};
use crate::store::{RestoreTail, Store};
use crate::transcript::import::{Handover, Moving, copy, finish};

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
                        row_bytes: 0,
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
    all.push(restored(store, id).await);
    all
}

/// What a start of the Controller learns about the session.
async fn restored(store: &Store, id: &str) -> String {
    let index = store.load_restore_index().await.unwrap();
    let row = index.into_iter().find(|row| row.meta.id == id).unwrap();
    assert_eq!(row.unavailable, None);
    let tail = store.load_restore_tail(id, row.event_count).await.unwrap();
    if let Some(history) = &tail.history {
        assert_eq!(history.event_count, row.event_count);
        assert_eq!(history.next_seq, row.next_seq);
    }
    let unused = [None, Some(2), Some(row.next_seq)].map(|to| row.startup_history_only(to));
    format!(
        "{:?} {:?} {:?} {} {:?} {:?} {:?} {:?} {}",
        (row.event_count, row.next_seq),
        (row.first_event_seq, row.last_event_seq),
        row.context_marker,
        row.awaiting_provider_recovery,
        row.last_event_at_ms,
        row.context_has_user_message(),
        unused,
        tail.events,
        tail.reached_start,
    )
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

#[tokio::test]
async fn a_start_learns_the_same_about_a_moved_session() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    let update = |kind: &str| json!({"kind":"update","update":{"sessionUpdate":kind}});
    let status = |status: &str| json!({"kind":"lifecycle","status":status});
    let switched = |resumed: bool| json!({"kind":"update","update":{"sessionUpdate":"agent_switched","resumesNative":resumed}});
    let refused = "Provider authentication required - sign in";
    let crashed = |detail: &str| json!({"kind":"lifecycle","status":"crashed","detail":detail});
    let end = |detail: Option<&str>| json!({"kind":"turn_end","stop_reason":"x","detail":detail});
    let (prompt, usage) = (update("user_message_chunk"), update("usage_update"));
    let sessions = [
        vec![],
        vec![status("starting"), status("running"), usage.clone()],
        vec![status("starting"), status("busy")],
        vec![status("starting"), json!({"kind":"update","update":{}})],
        vec![prompt.clone(), usage.clone(), status("exited")],
        vec![prompt.clone(), update("context_cleared"), usage],
        vec![prompt.clone(), switched(false)],
        vec![prompt, switched(true)],
        vec![crashed(refused)],
        vec![crashed(refused), status("crashed")],
        vec![crashed(refused), end(None)],
        vec![end(Some(refused)), status("running")],
        // More rows than one step reads.
        std::iter::once(update("agent_message_chunk"))
            .chain(std::iter::repeat_n(status("running"), 600))
            .collect(),
    ];
    let located = old.store.locate_transcripts(home.path().to_owned());
    located.await.unwrap();
    let mut before = Vec::new();
    for (index, rows) in sessions.iter().enumerate() {
        let id = format!("s{index}");
        old.store.insert_session(&session(&id)).await.unwrap();
        for (seq, row) in rows.iter().enumerate() {
            let insert = "INSERT INTO events(session_id,seq,ts_ms,payload) VALUES(?,?,?,?)";
            let seq = i64::try_from(seq).unwrap();
            let values = rusqlite::params![id, seq, 1_000 + seq, row.to_string()];
            old.db.execute(insert, values).unwrap();
        }
        let next = i64::try_from(rows.len()).unwrap();
        let set = "UPDATE sessions SET next_seq=? WHERE id=?";
        old.db.execute(set, rusqlite::params![next, id]).unwrap();
        before.push(restored(&old.store, &id).await);
    }
    // Only what never did anything counts as unused.
    for (index, before) in before.iter().enumerate() {
        let unused = before.contains("[true, true, true]");
        assert_eq!(unused, [0, 1, 8, 9].contains(&index), "{index}: {before}");
    }
    for (index, before) in before.iter().enumerate() {
        let id = format!("s{index}");
        let moved = finish(&old.gate, &old.store, &ledger, &id, Handover::default(), 5).await;
        assert!(moved.unwrap().is_some());
        old.db
            .execute("DELETE FROM events WHERE session_id=?", [&id])
            .unwrap();
        assert_eq!(&restored(&old.store, &id).await, before, "{id}");
    }
}

/// Neither a damaged row nor a lost ledger stops the start, or shows a moved
/// session with the old rows.
/// It waits for the main Store without a connection to the ledger, which has four.
#[tokio::test(flavor = "multi_thread")]
async fn settling_the_marks_keeps_nobody_from_the_ledger() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    small(&old, "s").await;
    let moved = finish(&old.gate, &old.store, &ledger, "s", Handover::default(), 5).await;
    assert!(moved.unwrap().is_some());
    old.store.mark_transcript("s", false).await.unwrap();
    let located = old.store.locate_transcripts(home.path().to_owned());
    located.await.unwrap();
    // Opening a connection could wait for the writer below, so open them now.
    drop(leave_one_connection(&old.store).await);
    // They return in tasks of their own. Before that a caller would open the
    // last connection of the pool, and that one would wait for the writer.
    let TestPool::Sqlite(main) = old.store.test_pool() else {
        panic!("needs SQLite");
    };
    let returned = async {
        while main.num_idle() < main.size() as usize {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), returned)
        .await
        .expect("the connections return to the pool");
    // The main Store takes no write now.
    old.db.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(old.store.ledger_connections(), (0, 0));
    let store = old.store.clone();
    let settles = tokio::spawn(async move { store.settle_transcript_marks().await });
    // It has read the ledger and given its connection back. The readers below
    // take all four, so before that it could still need one of them.
    let given_back = async {
        while !matches!(old.store.ledger_connections(), (open, idle) if open > 0 && open == idle) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), given_back)
        .await
        .expect("it keeps a connection to the ledger while it waits");
    assert!(!settles.is_finished());
    let mut readers = Vec::new();
    for _ in 0..4 {
        readers.push(old.store.transcript("s").await.unwrap());
    }
    old.db.execute_batch("COMMIT").unwrap();
    settles.await.unwrap().unwrap();
    for mut reader in readers {
        assert_eq!(reader.bounds(0..u64::MAX).await.unwrap().count, ROWS);
    }
}

/// Escaped text is longer in the row than in memory, so the size of the rows
/// decides where the tail begins, and not the one that is counted later.
#[tokio::test]
async fn the_tail_of_a_long_session_begins_at_the_same_row() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    old.store.insert_session(&session("s")).await.unwrap();
    let rows = (0..900).map(|seq| Envelope {
        session_id: "s".to_owned(),
        seq,
        event: text(&"\n".repeat(1_000)),
        cmid: None,
    });
    let rows: Vec<_> = rows.collect();
    let next = HashMap::from([("s".to_owned(), 900)]);
    old.store.upsert_event_batch(&rows, &next).await.unwrap();
    let before = old.store.load_restore_tail("s", 900).await.unwrap();
    assert!(before.events.len() > 400 && !before.reached_start);
    let moved = finish(&old.gate, &old.store, &ledger, "s", Handover::default(), 5).await;
    assert!(moved.unwrap().is_some());
    let store = located(&old, home.path()).await;
    let after = store.load_restore_tail("s", 900).await.unwrap();
    let seen = |tail: &RestoreTail| format!("{:?}", tail.events);
    assert_eq!(after.events.len(), before.events.len());
    assert_eq!(seen(&after), seen(&before));
    assert!(!after.reached_start);
}

#[tokio::test]
async fn a_session_that_cannot_be_read_is_named_and_the_others_start() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    for id in ["damaged", "tail", "good", "stays"] {
        small(&old, id).await;
    }
    for id in ["damaged", "tail", "good"] {
        let moved = finish(&old.gate, &old.store, &ledger, id, Handover::default(), 5).await;
        assert!(moved.unwrap().is_some());
    }
    let start = async |store: &Store| -> Vec<(String, bool, bool)> {
        let all = std::collections::HashSet::from(
            ["damaged", "tail", "good", "stays"].map(str::to_owned),
        );
        let sessions = store.load_startup_sessions(&all).await.unwrap();
        let mut found: Vec<_> = sessions
            .into_iter()
            .map(|row| {
                (
                    row.index.meta.id,
                    row.index.unavailable.is_some(),
                    row.tail.is_some(),
                )
            })
            .collect();
        found.sort();
        found
    };
    let expect = |unavailable: &[&str]| -> Vec<(String, bool, bool)> {
        let all = ["damaged", "good", "stays", "tail"];
        let named = |id: &str| unavailable.contains(&id);
        all.map(|id| (id.to_owned(), named(id), !named(id)))
            .to_vec()
    };
    // Without the ledger.
    assert_eq!(
        start(&old.store).await,
        expect(&["damaged", "good", "tail"])
    );
    let store = located(&old, home.path()).await;
    assert_eq!(start(&store).await, expect(&[]));

    let db = rusqlite::Connection::open(home.path().join("home.sqlite3")).unwrap();
    let spoil = |id: &str, kind: &str| {
        let spoil = "UPDATE core_transcript_rows SET payload='{'||payload
            WHERE session_id=? AND event_kind=?";
        assert!(db.execute(spoil, [id, kind]).unwrap() > 0);
    };
    spoil("damaged", "turn_end");
    spoil("tail", "update");
    assert_eq!(start(&store).await, expect(&["damaged", "tail"]));
    let error = store.load_restore_tail("tail", ROWS).await.err().unwrap();
    assert!(error.is::<crate::store::TranscriptUnavailable>());
    // It comes back without a new start.
    let repair =
        "UPDATE core_transcript_rows SET payload=substr(payload,2) WHERE payload LIKE '{{%'";
    assert!(db.execute(repair, []).unwrap() > 1);
    assert_eq!(start(&store).await, expect(&[]));
}

/// A ledger that could not be read at the start decides later what moved.
#[tokio::test]
async fn the_marks_are_settled_once_the_ledger_can_be_read() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    small(&old, "s").await;
    let moved = finish(&old.gate, &old.store, &ledger, "s", Handover::default(), 5).await;
    assert!(moved.unwrap().is_some());
    drop(ledger);
    old.store.unmark_transcript("s").await.unwrap();
    let file = home.path().join("home.sqlite3");
    let away = home.path().join("away");
    let db = rusqlite::Connection::open(&file).unwrap();
    db.pragma_update(None, "wal_checkpoint", "TRUNCATE").ok();
    drop(db);
    std::fs::rename(&file, &away).unwrap();
    std::fs::write(&file, b"damaged".repeat(1000)).unwrap();
    let store = &old.store;
    store
        .locate_transcripts(home.path().to_owned())
        .await
        .unwrap();
    assert!(store.settle_transcript_marks().await.is_err());
    std::fs::rename(&away, &file).unwrap();
    store.settle_transcript_marks().await.unwrap();
    old.db.execute("DELETE FROM events", []).unwrap();
    assert_eq!(count(store, "s").await.unwrap(), ROWS);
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

/// Not even in a release that names their Providers as movable by mistake.
#[tokio::test]
async fn a_session_that_used_an_anthropic_account_does_not_move() {
    const ALL: &[&str] = &[
        "codex",
        "antigravity",
        "claude-code",
        "claude-deepseek",
        "matrix-pi-anthropic",
    ];
    assert_eq!(MOVABLE, &ALL[..2]);
    assert_eq!(ANTHROPIC, &ALL[2..]);
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    let gate = gate(home.path(), TRANSCRIPTS);
    let mistaken = gate.clone().moving(ALL);
    small(&old, "now").await;
    small(&old, "before").await;
    for provider in ANTHROPIC {
        let set = "UPDATE sessions SET provider=? WHERE id='now'";
        assert_eq!(old.db.execute(set, [provider]).unwrap(), 1);
        let earlier = "UPDATE session_agents SET provider=? WHERE session_id='before'";
        assert_eq!(old.db.execute(earlier, [provider]).unwrap(), 1);
        for (gate, id) in [&gate, &mistaken]
            .into_iter()
            .flat_map(|gate| [(gate, "now"), (gate, "before")])
        {
            let refused = format!("transcript_stays: a session that used {provider} does not move");
            let copied = copy(gate, &old.store, &ledger, id).await.unwrap_err();
            assert_eq!(copied.to_string(), refused);
            let begun = Moving::begin(gate, &old.store, &ledger, id).await.err();
            assert_eq!(begun.unwrap().to_string(), refused);
            let moved = finish(gate, &old.store, &ledger, id, Handover::default(), 5).await;
            assert_eq!(moved.unwrap_err().to_string(), refused);
            assert_eq!(count(&old.store, id).await.unwrap(), ROWS);
        }
    }
    // Neither side has noted anything.
    let rows = "SELECT count(*) FROM core_transcript_sessions";
    let begun = ledger.read(|db| Ok(db.query_row(rows, [], |row| row.get::<_, i64>(0))?));
    assert_eq!(begun.unwrap(), 0);
    let notes = "SELECT count(*) FROM settings WHERE key LIKE 'transcript_ledger:%'";
    let notes = old
        .db
        .query_row(notes, [], |row| row.get::<_, i64>(0))
        .unwrap();
    assert_eq!(notes, 0);
}

/// The rows of a moved session count once.
#[tokio::test]
async fn the_number_of_stored_rows_stays_the_same_when_a_session_moves() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    small(&old, "s").await;
    small(&old, "stays").await;
    let rows = async |store: &Store| store.storage_metrics().await.unwrap().1;
    let all = i64::try_from(2 * ROWS).unwrap();
    assert_eq!(rows(&old.store).await, all);
    let moved = finish(&old.gate, &old.store, &ledger, "s", Handover::default(), 5).await;
    assert!(moved.unwrap().is_some());
    // Without the ledger the old rows are the best answer.
    assert_eq!(rows(&old.store).await, all);
    let store = located(&old, home.path()).await;
    assert_eq!(rows(&store).await, all);
    old.db
        .execute("DELETE FROM events WHERE session_id='s'", [])
        .unwrap();
    assert_eq!(rows(&store).await, all, "the ledger has them");
}
