//! Moving a session from the Hub's Store into the ledger.

use std::collections::BTreeMap;
use std::path::Path;

use rand::{Rng, SeedableRng, rngs::StdRng};
use rusqlite::{Connection, params};
use serde_json::Value;

use super::crash::{change, observed};
use super::projection::HubModel;
use super::reads::{answers, labels};
use super::{directory, open_home, text, tool, turn_end};
use crate::actor_ledger::{CoreTx, Ledger, WriteClass};
use crate::ledger_format::{self, LedgerState, PREFERENCES, TRANSCRIPTS};
use crate::store::Store;
use crate::store::fixtures::session;
use crate::store::transcript_source::{MOVABLE, staying};
use crate::store::transcripts::Find;
use crate::transcript::import::{Gate, Handover, copy, finish, finish_noted, is_moved};
use crate::transcript::position::{Arrival, Position};
use crate::transcript::record::{Body, Owner, Reader, StoredSession, TranscriptRecord as _};
use crate::transcript::sqlite::{self, TranscriptTables};
use crate::transcript::writer::{HubChange, Reading, TranscriptWriter, WriterPolicy};
use crate::transcript_anchors::anchor_key;

type Rows = BTreeMap<u64, String>;

/// The gate of a release that moves transcripts, on a host that refuses every
/// release below `reader`.
pub(super) fn gate(dir: &Path, reader: u32) -> Gate {
    let floor = dir.join(format!("floor-{reader}.json"));
    let text = format!(r#"{{"schema":1,"readerSchema":{reader}}}"#);
    std::fs::write(&floor, text).unwrap();
    Gate::switched(floor)
}

/// The Hub's Store, with a second connection that plays the Hub.
pub(super) struct Old {
    pub(super) store: Store,
    pub(super) db: Connection,
    pub(super) gate: Gate,
    _dir: tempfile::TempDir,
}

impl Old {
    pub(super) async fn new() -> Self {
        let dir = directory();
        let file = dir.path().join("main.sqlite3");
        let url = format!("sqlite://{}?mode=rwc", file.display());
        let store = Store::connect(&url, dir.path().join("images"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let db = Connection::open(file).unwrap();
        db.pragma_update(None, "foreign_keys", false).unwrap();
        Self {
            store,
            db,
            gate: gate(dir.path(), TRANSCRIPTS),
            _dir: dir,
        }
    }

    async fn session(&self, id: &str) {
        self.store.insert_session(&session(id)).await.unwrap();
    }

    /// Store what the Hub shows now.
    fn save(&self, id: &str, hub: &HubModel, forks: &BTreeMap<String, (u64, Rows)>) {
        self.db.execute_batch("BEGIN").unwrap();
        for table in ["events", "transcript_anchors"] {
            let sql = format!("DELETE FROM {table} WHERE session_id=?");
            self.db.execute(&sql, [id]).unwrap();
        }
        let sql = "DELETE FROM session_lineage_edges WHERE parent_session_id=?";
        self.db.execute(sql, [id]).unwrap();
        for (seq, payload) in hub.rows() {
            let row: Value = serde_json::from_str(&payload).unwrap();
            let seq = i64::try_from(seq).unwrap();
            self.db
                .execute(
                    "INSERT INTO events(session_id,seq,ts_ms,payload) VALUES(?,?,?,?)",
                    params![id, seq, 1_000 + seq, payload],
                )
                .unwrap();
            if let Some(key) = row.get("update").and_then(anchor_key) {
                self.db
                    .execute(
                        "INSERT OR REPLACE INTO transcript_anchors VALUES(?,?,?,0,1)",
                        params![id, key, seq],
                    )
                    .unwrap();
            }
        }
        for (fork, (before, _)) in forks {
            self.db
                .execute(
                    "INSERT INTO session_lineage_edges(child_session_id,parent_session_id,kind,
                         before_seq,created_at_ms) VALUES(?,?,'linked_fork',?,0)",
                    params![fork, id, i64::try_from(*before).unwrap()],
                )
                .unwrap();
        }
        let next = i64::try_from(hub.next_seq).unwrap();
        self.db
            .execute(
                "UPDATE sessions SET next_seq=? WHERE id=?",
                params![next, id],
            )
            .unwrap();
        self.db.execute_batch("COMMIT").unwrap();
    }

    fn dump(&self) -> Vec<String> {
        let sql = "SELECT format('%s %d %d %s',session_id,seq,ts_ms,payload) FROM events
                   ORDER BY session_id,seq";
        let mut query = self.db.prepare(sql).unwrap();
        let rows = query.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    }
}

fn page(ledger: &Ledger, session: &str, reader: Reader<'_>) -> Rows {
    let read = |db: &Connection| sqlite::page(db, session, reader, 0..u64::MAX, u32::MAX);
    let content = |body| match body {
        Body::Inline(payload) => payload.to_string(),
        Body::Object(digest) => String::from_utf8(ledger.cas().read(&digest).unwrap()).unwrap(),
    };
    let rows = ledger.read(read).unwrap();
    rows.into_iter()
        .map(|row| (row.seq, content(row.body)))
        .collect()
}

/// A session's Hub, which later hands over to a writer.
struct Moving {
    hub: HubModel,
    forks: BTreeMap<String, (u64, Rows)>,
    /// Names operations and forks; no two sessions share one.
    index: usize,
    /// The last event of the worker.
    sent: u64,
}

impl Moving {
    /// One random step, for the model and, after the move, for the writer.
    fn step(&mut self, rng: &mut StdRng, writer: Option<(&mut TranscriptWriter, &str)>) {
        self.index += 1;
        if rng.gen_bool(0.2) {
            let change = change(rng, &self.hub, self.index);
            self.hub.change(change.clone());
            match &change {
                // The old Store moves a fork's rows away.
                HubChange::Clear if writer.is_none() => self.forks.clear(),
                HubChange::Freeze {
                    before_seq,
                    fork_id,
                } if *before_seq > 0 => {
                    let seen = self.hub.rows().into_iter();
                    let seen = seen.filter(|(seq, _)| seq < before_seq).collect();
                    self.forks.insert(fork_id.clone(), (*before_seq, seen));
                }
                _ => {}
            }
            if let Some((writer, session)) = writer {
                let op = format!("op-{}", self.index);
                writer.hub(session, &op, change, 0).unwrap();
            }
            return;
        }
        let item = observed(rng);
        self.hub.worker(item.clone());
        self.sent += 1;
        if let Some((writer, session)) = writer {
            let read = || Ok(Reading::Observed(vec![item]));
            writer
                .machine(session, ("w", self.sent), Arrival::Later, 0, read)
                .unwrap();
        }
    }
}

/// However the Hub's part of a history ends, the writer goes on from an import
/// as the Hub would have gone on itself.
#[tokio::test]
async fn an_imported_session_goes_on_as_the_hub_would() {
    let old = Old::new().await;
    let home = directory();
    let mut ledger = Ledger::start(open_home(home.path()));
    let located = old.store.locate_transcripts(home.path().to_owned());
    located.await.unwrap();
    let (mut rows, mut again, mut open, mut held) = (0, 0, 0, 0);
    for seed in 0..150 {
        println!("seed {seed}");
        let mut rng = StdRng::seed_from_u64(seed);
        let id = format!("s{seed}");
        old.session(&id).await;
        let mut moving = Moving {
            hub: HubModel::default(),
            forks: BTreeMap::new(),
            index: usize::try_from(seed).unwrap() * 1_000,
            sent: 0,
        };
        // Copies while the Hub goes on.
        for _ in 0..rng.gen_range(0..3) {
            for _ in 0..rng.gen_range(0..40) {
                moving.step(&mut rng, None);
            }
            old.save(&id, &moving.hub, &moving.forks);
            let copied = copy(&old.gate, &old.store, &ledger, &id).await.unwrap();
            assert_eq!(copied.rows, u64::try_from(moving.hub.rows().len()).unwrap());
            let nothing = copy(&old.gate, &old.store, &ledger, &id).await.unwrap();
            assert_eq!((nothing.written, nothing.deleted), (0, 0));
            assert_eq!(nothing.digest, copied.digest);
            assert!(!ledger.read(|db| is_moved(db, &id)).unwrap());
        }
        for _ in 0..rng.gen_range(0..20) {
            moving.step(&mut rng, None);
        }
        let late = [tool("tool_call", "t1", "pending"), text("late")];
        let late = late.into_iter().filter(|_| rng.gen_bool(0.3));
        let open_rows = moving.hub.settle(late.collect());
        open += open_rows.len();
        old.save(&id, &moving.hub, &moving.forks);
        let forks: Vec<_> = moving.forks.keys().cloned().collect();
        let asked = answers(&old.store, &id, &forks).await;
        let handover = Handover {
            positions: vec![Position {
                worker_epoch: "w".to_owned(),
                durable: moving.sent,
            }],
            open_rows,
        };
        let moved = finish(&old.gate, &old.store, &ledger, &id, handover, 5)
            .await
            .unwrap();
        let moved = moved.unwrap();
        // Whatever becomes of the old rows, they answer nothing any more.
        let spoil = "UPDATE events SET payload='{}' WHERE session_id=?";
        old.db.execute(spoil, [&id]).unwrap();
        assert_eq!(answers(&old.store, &id, &forks).await, asked);
        rows += moved.rows;
        again += moved.rows - moved.written;
        assert_eq!(page(&ledger, &id, Reader::Session), moving.hub.rows());

        let mut writer = TranscriptWriter::new(WriterPolicy::default());
        writer
            .open(&id, ledger.load(&id).unwrap().unwrap())
            .unwrap();
        for _ in 0..rng.gen_range(1..60) {
            moving.step(&mut rng, Some((&mut writer, &id)));
        }
        writer.flush();
        assert!(writer.write_due(&mut ledger, 9).errors.is_empty());
        assert_eq!(page(&ledger, &id, Reader::Session), moving.hub.rows());
        // The writer labels its rows as the import does.
        let mut now = old.store.transcript(&id).await.unwrap();
        let shown = now.find(&Find::default()).await.unwrap();
        assert_eq!(shown.len(), moving.hub.rows().len());
        let outline = now.outline(&Find::default()).await.unwrap();
        assert_eq!(outline, shown.iter().map(labels).collect::<Vec<_>>());
        for (fork, (_, seen)) in &moving.forks {
            held += 1;
            assert_eq!(&page(&ledger, &id, Reader::Fork(fork)), seen, "{fork}");
        }
    }
    println!("{rows} rows, {again} copied before, {open} open, {held} forks");
    assert!(rows > 1_000 && again > 300 && open > 10 && held > 50);
}

/// One session of three rows and a worker, with its Hub.
pub(super) async fn small(old: &Old, id: &str) -> HubModel {
    old.session(id).await;
    let mut hub = HubModel::default();
    hub.worker(text("a").into());
    hub.worker(turn_end().into());
    hub.worker(text(&"b".repeat(sqlite::LARGE_ROW)).into());
    hub.settle(Vec::new());
    old.save(id, &hub, &BTreeMap::new());
    hub
}

fn delete(ledger: &Ledger, id: &'static str) {
    let delete = |tx: &CoreTx<'_, TranscriptTables>| sqlite::delete(tx, id, 1);
    ledger
        .write(WriteClass::Command, move |home| home.core(delete))
        .unwrap();
}

#[tokio::test]
async fn until_the_last_commit_the_hub_keeps_the_session() {
    let old = Old::new().await;
    let home = directory();
    let mut ledger = Ledger::start(open_home(home.path()));
    let mut hub = small(&old, "s").await;
    copy(&old.gate, &old.store, &ledger, "s").await.unwrap();
    let unfinished = ledger.read(sqlite::images).unwrap_err();
    assert!(unfinished.to_string().contains("unfinished"));
    // Neither a writer nor a reader takes a copy for the transcript.
    assert!(ledger.load("s").is_err());
    let mut writer = TranscriptWriter::new(WriterPolicy::default());
    writer.open("s", StoredSession::default()).unwrap();
    let read = || Ok(Reading::Observed(vec![turn_end().into()]));
    writer
        .machine("s", ("w", 1), Arrival::First, 0, read)
        .unwrap();
    let report = writer.write_due(&mut ledger, 0);
    assert!(format!("{:#}", report.errors[0]).contains("the Hub keeps"));
    let page = |db: &Connection| sqlite::page(db, "s", Reader::Session, 0..9, 9);
    assert!(ledger.read(page).is_err());

    // Given up, it leaves nothing, and can start again.
    delete(&ledger, "s");
    let left = |db: &Connection| {
        let sql = "SELECT (SELECT count(*) FROM core_transcript_sessions)
                   +(SELECT count(*) FROM core_transcript_rows)
                   +(SELECT count(*) FROM core_objects)";
        Ok(db.query_row(sql, [], |row| row.get::<_, i64>(0))?)
    };
    assert_eq!(ledger.read(left).unwrap(), 0);
    hub.worker(text("c").into());
    hub.settle(Vec::new());
    old.save("s", &hub, &BTreeMap::new());

    let reserved = "INSERT INTO session_duplicate_receipts(owner_user_id,source_session_id,
        operation_id,fingerprint,destination_session_id,state,created_at_ms,updated_at_ms)
        VALUES('u','s','o','f','d','reserved',0,0)";
    old.db.execute(reserved, []).unwrap();
    let handover = |durable| Handover {
        positions: vec![Position {
            worker_epoch: "w".to_owned(),
            durable,
        }],
        open_rows: Vec::new(),
    };
    let forking = finish(&old.gate, &old.store, &ledger, "s", handover(7), 5).await;
    assert!(forking.unwrap_err().to_string().contains("fork"));
    let done = "UPDATE session_duplicate_receipts SET state='ready'";
    old.db.execute(done, []).unwrap();
    let missing = Handover {
        open_rows: vec![(99, crate::persistence::blocks::OpenKind::Tool)],
        ..handover(7)
    };
    let missing = finish(&old.gate, &old.store, &ledger, "s", missing, 5).await;
    assert!(missing.is_err(), "the Hub names a row that is not there");
    assert!(!ledger.read(|db| is_moved(db, "s")).unwrap());

    let before = old.dump();
    let moved = finish(&old.gate, &old.store, &ledger, "s", handover(7), 5).await;
    assert!(moved.unwrap().is_some());
    assert_eq!(old.dump(), before, "the old rows are only read");
    ledger.read(sqlite::images).unwrap();
    // The reply was lost, and the caller asks again. Nothing copies any more.
    let again = finish(&old.gate, &old.store, &ledger, "s", handover(9), 6).await;
    assert_eq!(again.unwrap(), None);
    assert!(copy(&old.gate, &old.store, &ledger, "s").await.is_err());
    let stored = ledger.load("s").unwrap().unwrap();
    assert_eq!(stored.positions[0].durable, 7);
    let skipped = ledger.read(|db| sqlite::skipped(db, "s")).unwrap();
    assert_eq!((skipped[0].first, skipped[0].through), (1, 7));
    let pending = |db: &Connection| sqlite::pending(db, ledger.cas(), Owner::Hub, 0, 9);
    assert!(ledger.read(pending).unwrap().is_empty(), "no old decision");
    assert!(
        copy(&old.gate, &old.store, &ledger, "unknown")
            .await
            .is_err()
    );
}

/// The first move marks the ledger, and nothing before it does.
#[tokio::test]
async fn no_session_moves_before_older_releases_are_refused() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    small(&old, "s").await;
    let required = || ledger.read(ledger_format::required_reader).unwrap();
    // The host would still activate a release that knows the preferences only.
    let early = gate(home.path(), PREFERENCES);
    // This release does not put the format in use, whatever the host allows.
    let floor = home.path().join("floor-transcripts.json");
    gate(home.path(), TRANSCRIPTS);
    let unswitched = Gate::new(floor);
    assert!(!ledger_format::WRITES.contains(&TRANSCRIPTS));
    let noted = || {
        let sql = "SELECT count(*) FROM settings WHERE key='transcript_ledger:in_use'";
        let count = old.db.query_row(sql, [], |row| row.get::<_, i64>(0));
        count.unwrap()
    };
    for refused in [&early, &unswitched] {
        assert!(copy(refused, &old.store, &ledger, "s").await.is_err());
        let moved = finish(refused, &old.store, &ledger, "s", Handover::default(), 5).await;
        assert!(moved.is_err());
        assert_eq!(noted(), 0, "the image collector goes on as before");
        assert!(!ledger.read(|db| is_moved(db, "s")).unwrap());
    }
    copy(&old.gate, &old.store, &ledger, "s").await.unwrap();
    assert_eq!((noted(), required()), (1, None), "a copy is not in use");
    let moved = finish(&old.gate, &old.store, &ledger, "s", Handover::default(), 5).await;
    assert!(moved.unwrap().is_some());
    assert_eq!(required(), Some(TRANSCRIPTS));
    // The release as it is now refuses to start on it.
    const { assert!(ledger_format::READER < TRANSCRIPTS) };
    let state = ledger_format::inspect(home.path());
    assert!(matches!(state, LedgerState::TooNew(_)), "{state:?}");
}

/// Import every session of a real Store into ledgers that are thrown away, and
/// compare. It prints numbers only and opens the Store read-only:
/// `MATRIX_IMPORT_FROM=<file>`, optionally with `MATRIX_IMPORT_LIMIT`.
#[tokio::test]
#[ignore = "needs a Store to read"]
async fn every_session_of_a_given_store_can_be_imported() {
    let file = std::env::var("MATRIX_IMPORT_FROM").unwrap();
    let limit =
        std::env::var("MATRIX_IMPORT_LIMIT").map_or(u32::MAX, |limit| limit.parse().unwrap());
    let images = directory();
    let gate = gate(images.path(), TRANSCRIPTS);
    let store = Store::connect_read_only(&format!("sqlite://{file}"), images.path().to_owned())
        .await
        .unwrap();
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let db = Connection::open_with_flags(&file, flags).unwrap();
    let sql = "SELECT session_id FROM events GROUP BY 1 ORDER BY sum(length(payload)) DESC LIMIT ?";
    let mut query = db.prepare(sql).unwrap();
    let sessions = query.query_map([limit], |row| row.get(0)).unwrap();
    let sessions: Vec<String> = sessions.collect::<Result<_, _>>().unwrap();
    let (mut moved, mut rows, mut slowest) = (0, 0, std::time::Duration::ZERO);
    let mut failures = BTreeMap::<String, u32>::new();
    let mut other_anchors = 0;
    let mut stay = 0;
    for id in &sessions {
        let head = store.transcript_head(id).await.unwrap().unwrap();
        if staying(&head.providers, MOVABLE).is_some() {
            stay += 1;
            continue;
        }
        let home = directory();
        let mut ledger = Ledger::start(open_home(home.path()));
        let start = std::time::Instant::now();
        let last = finish_noted(&gate, &store, &ledger, id, Handover::default(), 5, false).await;
        match last {
            Ok(copied) => {
                moved += 1;
                rows += copied.unwrap().rows;
                slowest = slowest.max(start.elapsed());
                let stored = ledger.load(id).unwrap().unwrap();
                let named = |key: &str| head.anchors.get(key).copied();
                let other = stored.anchors.iter();
                let other = other.filter(|one| named(&one.key).is_some_and(|seq| seq != one.seq));
                other_anchors += other.count();
            }
            Err(error) => {
                // The innermost cause names no content of the row.
                let cause = error.to_string();
                let words = cause
                    .split_whitespace()
                    .filter(|word| !word.contains(id.as_str()));
                let words = words.map(|word| word.trim_matches(|c: char| c.is_ascii_digit()));
                *failures
                    .entry(words.collect::<Vec<_>>().join(" "))
                    .or_default() += 1;
            }
        }
    }
    println!(
        "{} sessions, {stay} stay, {moved} moved, {rows} rows, {other_anchors} other anchors, \
         longest import {slowest:?}, failures {failures:?}",
        sessions.len()
    );
    assert_eq!(moved + stay, sessions.len());
}
