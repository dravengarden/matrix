//! The three moves on a copy of real data, there and back, twice: once with
//! nothing in between and once in use. It prints counts and times, never a row.
//!
//! `MATRIX_REHEARSAL_DIR` names a private directory with `main.sqlite`,
//! `home/home.sqlite3` and `data/project-placement.json`.
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use matrix_store::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup, WriteClass},
    ledger_format,
    placement_record::import_for_test,
    store::{
        Store,
        experiments::{ExperimentActorKind, ExperimentState},
    },
};
use rusqlite::{Connection, types::Value};
use serde_json::json;

use super::{Policy, Store as Placement, home::Places};

type Row = Vec<(String, Value)>;

const TABLES: [&str; 8] = [
    "agent_api_operations",
    "experiments",
    "experiment_revisions",
    "experiment_proposals",
    "experiment_audit_log",
    "experiment_decision_snapshots",
    "session_experiment_assignments",
    "sqlite_sequence",
];

fn rows(db: &Path, query: &str) -> Vec<Row> {
    let db = Connection::open(db).unwrap();
    db.busy_timeout(Duration::from_secs(30)).unwrap();
    let mut query = db.prepare(query).unwrap();
    let names: Vec<String> = query.column_names().map(str::to_owned).collect();
    query
        .query_map([], |row| {
            names
                .iter()
                .enumerate()
                .map(|(at, name)| Ok((name.clone(), row.get(at)?)))
                .collect()
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn main_rows(db: &Path) -> Vec<Vec<Row>> {
    TABLES
        .iter()
        .map(|table| rows(db, &format!("SELECT * FROM {table} ORDER BY rowid")))
        .collect()
}

/// Order does not count: a row that comes back can get another place.
fn assert_same(what: &str, left: &[Row], right: &[Row]) {
    let sorted = |rows: &[Row]| {
        let mut rows: Vec<_> = rows.iter().map(|row| format!("{row:?}")).collect();
        rows.sort_unstable();
        rows
    };
    assert_eq!(left.len(), right.len(), "{what}: number of rows");
    assert!(sorted(left) == sorted(right), "{what}: a row differs");
}

/// Each column of the main Store has the same value in the record.
fn assert_records(ledger: &Path, table: &str, key: &str, main: &[Row]) {
    let query = format!("SELECT record FROM {table}");
    let records: Vec<serde_json::Value> = rows(ledger, &query)
        .into_iter()
        .map(|row| match &row[0].1 {
            Value::Text(text) => serde_json::from_str(text).unwrap(),
            _ => panic!("{table}: no text"),
        })
        .collect();
    assert_eq!(records.len(), main.len(), "{table}: number of rows");
    for row in main {
        let same = |record: &serde_json::Value| {
            row.iter()
                .all(|(name, value)| match (&record[name], value) {
                    (serde_json::Value::Null, Value::Null) => true,
                    (serde_json::Value::Bool(a), Value::Integer(b)) => i64::from(*a) == *b,
                    (serde_json::Value::Number(a), Value::Integer(b)) => a.as_i64() == Some(*b),
                    (serde_json::Value::String(a), Value::Text(b)) => a == b,
                    _ => false,
                })
        };
        let found = records.iter().filter(|record| same(record)).count();
        assert_eq!(found, 1, "{table}: a row by {key} differs");
    }
}

/// How long another writer waits, at worst, while `work` runs.
struct Waits {
    stop: Arc<AtomicBool>,
    main: std::thread::JoinHandle<Duration>,
    ledger: std::thread::JoinHandle<Duration>,
}

fn longest(stop: &AtomicBool, mut write: impl FnMut()) -> Duration {
    let mut longest = Duration::ZERO;
    while !stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        write();
        longest = longest.max(started.elapsed());
        std::thread::sleep(Duration::from_micros(200));
    }
    longest
}

impl Waits {
    fn start(main: &Path, ledger: &Ledger) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (first, second) = (Arc::clone(&stop), Arc::clone(&stop));
        let mut db = Connection::open(main).unwrap();
        db.busy_timeout(Duration::from_secs(60)).unwrap();
        // SQLite's own waiting sleeps up to 100 ms between two tries.
        db.busy_handler(Some(|_| {
            std::thread::sleep(Duration::from_micros(200));
            true
        }))
        .unwrap();
        let ledger = ledger.clone();
        Self {
            stop,
            main: std::thread::spawn(move || {
                longest(&first, || {
                    db.execute_batch("BEGIN IMMEDIATE; ROLLBACK").unwrap();
                })
            }),
            ledger: std::thread::spawn(move || {
                longest(&second, || {
                    ledger.write(WriteClass::Control, |_| Ok(())).unwrap();
                })
            }),
        }
    }

    fn report(self, what: &str, took: Duration) {
        self.stop.store(true, Ordering::Relaxed);
        println!(
            "{what}: {took:.1?}; a writer waited at most {:.1?} for the main Store, {:.1?} for the ledger",
            self.main.join().unwrap(),
            self.ledger.join().unwrap()
        );
    }
}

struct Copy {
    dir: PathBuf,
    store: Store,
    placement: Placement,
    ledger: Ledger,
}

impl Copy {
    fn main(&self) -> PathBuf {
        self.dir.join("main.sqlite")
    }

    fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    fn places(&self) -> Places {
        Places {
            directory: self.dir.join("data"),
            home: Some(self.home()),
        }
    }

    fn sizes(&self, when: &str) {
        let of = |name: &str| {
            std::fs::metadata(self.home().join(name)).map_or(0, |file| file.len() / 1024)
        };
        println!(
            "{when}: ledger {} KiB, its log {} KiB",
            of("home.sqlite3"),
            of("home.sqlite3-wal")
        );
    }

    async fn there(&self) {
        let floor = self.dir.join("floor");
        let main = self.main();

        let waits = Waits::start(&main, &self.ledger);
        let started = Instant::now();
        self.placement
            .move_as(&self.places(), &self.ledger, &floor, import_for_test)
            .unwrap();
        waits.report("placement there", started.elapsed());

        let waits = Waits::start(&main, &self.ledger);
        let started = Instant::now();
        let moved = self
            .store
            .move_receipts_for_test(&self.home(), &self.ledger, &floor)
            .await
            .unwrap();
        waits.report("receipts there", started.elapsed());
        println!("{moved:?}");

        let waits = Waits::start(&main, &self.ledger);
        let started = Instant::now();
        self.store
            .move_experiments_for_test(&self.home(), &self.ledger, &floor)
            .await
            .unwrap();
        waits.report("experiments there", started.elapsed());
        self.sizes("after the moves");
    }

    async fn back(&self) {
        let main = self.main();
        let waits = Waits::start(&main, &self.ledger);
        let started = Instant::now();
        self.store.return_experiments(&self.ledger).await.unwrap();
        waits.report("experiments back", started.elapsed());

        let waits = Waits::start(&main, &self.ledger);
        let started = Instant::now();
        self.store.return_receipts(&self.ledger).await.unwrap();
        waits.report("receipts back", started.elapsed());

        let waits = Waits::start(&main, &self.ledger);
        let started = Instant::now();
        self.placement
            .move_to_file(&self.places(), &self.ledger)
            .unwrap();
        waits.report("placement back", started.elapsed());
    }

    /// Every row of the ledger against the main Store as it was.
    fn compare_ledger(&self, before: &[Vec<Row>], file: &[u8]) {
        let ledger = self.home().join("home.sqlite3");
        let stayed = "NOT EXISTS(SELECT 1 FROM sessions s WHERE s.id=parent_session_id)";
        let main = rows(
            &self.main(),
            &format!(
                "SELECT owner_user_id AS owner,parent_session_id AS session,\
                 operation_id AS operation,request_hash,result,created_at_ms \
                 FROM agent_api_operations WHERE owner_user_id<>'matrix.moved' AND NOT {stayed}"
            ),
        );
        let moved = rows(
            &ledger,
            "SELECT owner,session,operation,request_hash,result,created_at_ms \
             FROM core_receipts_operations",
        );
        assert_same("receipts", &main, &moved);
        for (table, key, at) in [
            ("core_experiments_definitions", "id", 1),
            ("core_experiments_revisions", "revision", 2),
            ("core_experiments_proposals", "proposal_id", 3),
            ("core_experiments_audit", "id", 4),
            ("core_experiments_snapshots", "snapshot_id", 5),
        ] {
            assert_records(&ledger, table, key, &before[at]);
        }
        let text = rows(&ledger, "SELECT text FROM core_placement_record");
        assert!(text[0][0].1 == Value::Blob(file.to_vec()), "placement");
        println!("compared {} receipts in the ledger", moved.len());
    }

    /// What the API shows, for every owner, experiment and session.
    async fn answers(&self) -> Vec<String> {
        let mut out = Vec::new();
        let text = |row: &Row| match &row[0].1 {
            Value::Text(text) => text.clone(),
            _ => panic!("no text"),
        };
        for owner in rows(&self.main(), "SELECT id FROM users").iter().map(text) {
            let list = self.store.list_experiments(&owner, None, None, 200, 0);
            for row in list.await.unwrap() {
                let audit = self.store.list_experiment_audit_log(&owner, &row.id, 200);
                out.push(serde_json::to_string(&(&row, audit.await.unwrap())).unwrap());
            }
            let list = self.store.list_experiment_proposals(&owner, None, None);
            out.push(serde_json::to_string(&list.await.unwrap()).unwrap());
            let start = (i64::MAX, String::new(), String::new());
            let page = self.store.superagent_activity(&owner, &start).await;
            out.push(serde_json::to_string(&page.unwrap()).unwrap());
        }
        for session in rows(&self.main(), "SELECT id FROM sessions")
            .iter()
            .map(text)
        {
            let list = self.store.list_session_experiment_assignments(&session);
            out.push(serde_json::to_string(&list.await.unwrap()).unwrap());
        }
        out
    }

    /// Replay every receipt that moved, admit new ones, and change an
    /// experiment and the placement.
    async fn use_it(&self) {
        let field = |row: &Row, at: usize| match &row[at].1 {
            Value::Text(text) => text.clone(),
            _ => panic!("no text"),
        };
        let query = "SELECT owner,session,operation,request_hash FROM core_receipts_operations";
        let moved = rows(&self.home().join("home.sqlite3"), query);
        let (mut total, mut worst) = (Duration::ZERO, Duration::ZERO);
        for row in &moved {
            let started = Instant::now();
            let known = self
                .store
                .lookup_agent_operation(
                    &field(row, 0),
                    &field(row, 1),
                    &field(row, 2),
                    &field(row, 3),
                )
                .await
                .unwrap();
            total += started.elapsed();
            worst = worst.max(started.elapsed());
            assert!(known.is_some(), "a receipt is new");
        }
        let count = u32::try_from(moved.len()).unwrap();
        println!("replay: {:.1?} each, at most {worst:.1?}", total / count);
        let (owner, session) = (field(&moved[0], 0), field(&moved[0], 1));
        let started = Instant::now();
        for at in 0..200 {
            let operation = format!("rehearsal-{at}");
            self.store
                .admit_agent_operation(&owner, &session, &operation, "h")
                .await
                .unwrap();
            self.store
                .finish_agent_operation(&owner, &session, &operation, &json!({"at": at}))
                .await
                .unwrap();
        }
        println!("admit and finish: {:.1?} each", started.elapsed() / 200);

        let running = Some(ExperimentState::Running);
        for user in rows(&self.main(), "SELECT id FROM users") {
            let owner = field(&user, 0);
            let list = self.store.list_experiments(&owner, running, None, 200, 0);
            for experiment in list.await.unwrap() {
                let started = Instant::now();
                self.store
                    .halt_experiment_safety(
                        &owner,
                        &experiment.id,
                        &json!({}),
                        ExperimentActorKind::HumanUi,
                        None,
                        r#"{"kind":"rehearsal"}"#,
                        "rehearsal",
                    )
                    .await
                    .unwrap();
                println!("stop an experiment: {:.1?}", started.elapsed());
            }
        }
        let revision = self.placement.snapshot().revision;
        let started = Instant::now();
        self.placement
            .update(&revision, "rehearsal".into(), Policy::default(), false)
            .unwrap();
        println!("edit the placement: {:.1?}", started.elapsed());
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a private copy of real data"]
async fn moves_on_a_copy_of_real_data() {
    let dir = PathBuf::from(std::env::var("MATRIX_REHEARSAL_DIR").expect("the private copy"));
    let floor = format!(
        r#"{{"schema":1,"readerSchema":{}}}"#,
        ledger_format::EXPERIMENTS
    );
    std::fs::write(dir.join("floor"), floor).unwrap();
    let url = format!("sqlite://{}/main.sqlite", dir.display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    let limit = rows(
        &dir.join("home/home.sqlite3"),
        "SELECT daily_limit FROM home",
    );
    let Value::Integer(limit) = limit[0][0].1 else {
        panic!("no limit")
    };
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let writer = HomeWriter::open(&dir.join("home"), limit, 4096, Startup::Live, evidence);
    let copy = Copy {
        placement: Placement::new(&dir.join("data"), None).unwrap(),
        ledger: Ledger::start(writer.unwrap()),
        store,
        dir,
    };
    let file = std::fs::read(copy.dir.join("data/project-placement.json")).unwrap();
    let before = main_rows(&copy.main());
    let answers = copy.answers().await;
    copy.sizes("before");

    copy.there().await;
    copy.compare_ledger(&before, &file);
    assert!(copy.answers().await == answers, "an answer differs there");
    copy.back().await;
    let after = main_rows(&copy.main());
    for (at, table) in TABLES.iter().enumerate() {
        assert_same(table, &before[at], &after[at]);
    }
    assert!(std::fs::read(copy.dir.join("data/project-placement.json")).unwrap() == file);
    println!("round 1: all rows are as before");

    copy.there().await;
    copy.use_it().await;
    let answers = copy.answers().await;
    let placement = serde_json::to_vec_pretty(&copy.placement.snapshot()).unwrap();
    copy.back().await;
    assert!(copy.answers().await == answers, "an answer differs back");
    let after = main_rows(&copy.main());
    let (new, old): (Vec<Row>, Vec<Row>) = after[0].iter().cloned().partition(
        |row| matches!(&row[2].1, Value::Text(operation) if operation.starts_with("rehearsal-")),
    );
    assert_eq!(new.len(), 200);
    assert_same("receipts after use", &before[0], &old);
    let saved = std::fs::read(copy.dir.join("data/project-placement.json")).unwrap();
    assert!(saved == placement, "the edited placement differs");
    println!("round 2: the old rows are as before, and every change came back");
}
