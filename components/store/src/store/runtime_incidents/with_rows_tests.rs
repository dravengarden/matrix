use std::collections::HashMap;
use std::sync::Arc;

use super::*;
use crate::agent_model::{Event, Status};
use crate::model::Envelope;
use crate::store::fixtures::{SqliteWriteLatch, TranscriptHome, session};
use crate::transcript::record::Commit;
use crate::transcript::sqlite;

const STATES: &str = "SELECT id,state FROM core_signal_incidents ORDER BY id";
const ROWS: &str = "SELECT CAST(seq AS TEXT),session_id FROM core_transcript_rows ORDER BY seq";

struct World {
    store: Store,
    home: TranscriptHome,
    _dir: tempfile::TempDir,
}

fn row(seq: u64) -> Envelope {
    Envelope {
        session_id: "s".into(),
        seq,
        cmid: None,
        event: Event::Lifecycle {
            status: Status::Crashed,
            detail: None,
        },
    }
}

fn opened(seq: u64) -> RowIncident {
    let write = RuntimeIncidentWrite {
        id: format!("i{seq}"),
        occurred_at_ms: 7,
        source: "controller".into(),
        classification: "runtime_failure".into(),
        severity: "critical".into(),
        state: "active".into(),
        summary: "it ended".into(),
        fingerprint: "f".into(),
        session_id: Some("s".into()),
        client_id: None,
        machine_id: None,
        trace_id: None,
        build: None,
        evidence_start_ms: 0,
        evidence_end_ms: 9,
        detail: serde_json::json!({"lifecycle_seq": seq}),
    };
    RowIncident {
        session_id: "s".into(),
        seq,
        change: IncidentChange::Opened(Box::new(write)),
    }
}

fn recovered(seq: u64) -> RowIncident {
    let change = IncidentChange::Recovered {
        at_ms: 7,
        outcome: "session_busy",
    };
    RowIncident {
        session_id: "s".into(),
        seq,
        change,
    }
}

impl World {
    /// The transcript of `s` has moved, with one row.
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}?mode=rwc", dir.path().join("m").display());
        let store = Store::connect(&url, dir.path().join("a")).await.unwrap();
        store.migrate().await.unwrap();
        store.insert_session(&session("s")).await.unwrap();
        let next = HashMap::from([("s".to_owned(), 1)]);
        store.upsert_event_batch(&[row(0)], &next).await.unwrap();
        let home = TranscriptHome::new(&store).await;
        home.take(&store, "s", &[]).await;
        Self {
            store,
            home,
            _dir: dir,
        }
    }

    async fn commit(&self, seqs: std::ops::Range<u64>, incidents: Vec<RowIncident>) -> Commit {
        let commit = self.home.commit_of("s", seqs.map(row).collect()).await;
        Commit {
            incidents,
            ..commit
        }
    }

    async fn stored(&self, commit: &Commit) -> Result<usize> {
        sqlite::store(&self.home.ledger, Arc::new(commit.clone())).await
    }

    fn states(&self) -> Vec<(String, String)> {
        self.home.pairs(STATES)
    }
}

fn pairs(all: &[(&str, &str)]) -> Vec<(String, String)> {
    all.iter()
        .map(|(a, b)| ((*a).into(), (*b).into()))
        .collect()
}

#[tokio::test]
async fn a_commit_stores_the_incidents_of_its_rows_in_their_order() {
    let world = World::new().await;
    world.home.take_incidents(&world.store).await.unwrap();
    let mut incidents = vec![opened(1), recovered(2), opened(3)];
    world.store.name_machines(&mut incidents).await;
    let commit = world.commit(1..4, incidents).await;
    assert_eq!(world.stored(&commit).await.unwrap(), 0);
    let states = pairs(&[("i1", "recovered"), ("i3", "active")]);
    assert_eq!(world.states(), states);
    let machine = world.store.machine_of_session("s").await.unwrap();
    let all = world.store.runtime_incidents(5).await.unwrap();
    assert!(machine.is_some() && all.iter().all(|one| one.machine_id == machine));

    // Its answer was lost, and the same rows come again.
    assert_eq!(world.stored(&commit).await.unwrap(), 0);
    assert_eq!(world.states(), states);
    // A later recovery ends what is left.
    let later = world.commit(4..5, vec![recovered(4)]).await;
    world.stored(&later).await.unwrap();
    let states = pairs(&[("i1", "recovered"), ("i3", "recovered")]);
    assert_eq!(world.states(), states);
}

#[tokio::test]
async fn while_the_main_store_has_the_incidents_a_commit_stores_none() {
    let world = World::new().await;
    let commit = world.commit(1..2, vec![opened(1)]).await;
    assert_eq!(world.stored(&commit).await.unwrap(), 0);
    let tables = "SELECT name,name FROM sqlite_schema WHERE name='core_signal_incidents'";
    assert_eq!(world.home.pairs(tables), []);
    assert_eq!(world.home.pairs(ROWS).len(), 2);
}

#[tokio::test]
async fn an_incident_that_cannot_be_stored_costs_neither_its_row_nor_the_others() {
    let world = World::new().await;
    world.home.take_incidents(&world.store).await.unwrap();
    let db = Connection::open(world.home.path().join("home.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER broken AFTER INSERT ON core_signal_incidents WHEN NEW.id='i2'
            BEGIN SELECT RAISE(ABORT,'broken'); END;",
    )
    .unwrap();
    let commit = world
        .commit(1..4, vec![opened(1), opened(2), opened(3)])
        .await;
    assert_eq!(world.stored(&commit).await.unwrap(), 1);
    let states = pairs(&[("i1", "active"), ("i3", "active")]);
    assert_eq!(world.states(), states);
    assert_eq!(world.home.pairs(ROWS).len(), 4);
}

#[tokio::test]
async fn a_refused_commit_leaves_no_incident() {
    let world = World::new().await;
    world.home.take_incidents(&world.store).await.unwrap();
    let mut commit = world.commit(1..2, vec![opened(1)]).await;
    commit.sessions[0].continues = Some(9);
    assert!(world.stored(&commit).await.is_err());
    assert_eq!(world.states(), []);
    assert_eq!(world.home.pairs(ROWS).len(), 1);
}

/// Between the commit of a row and its effects its incident is in neither place.
#[tokio::test]
async fn the_incidents_wait_until_every_row_is_applied() {
    let world = World::new().await;
    let commit = world.commit(1..2, vec![opened(1)]).await;
    world.stored(&commit).await.unwrap();
    let refused = world.home.take_incidents(&world.store).await.unwrap_err();
    assert!(refused.to_string().contains("not applied"), "{refused:#}");
    assert!(!world.store.rows_bring_incidents().await.unwrap());
    let set = async |sql: &str| world.store.execute_for_test(sql).await.unwrap();

    set("UPDATE sessions SET next_seq=2").await;
    world.home.take_incidents(&world.store).await.unwrap();
    assert!(world.store.rows_bring_incidents().await.unwrap());
}

/// It may have moved a moment ago, after the positions were read.
#[tokio::test]
async fn a_session_that_the_main_store_does_not_know_keeps_the_incidents() {
    let world = World::new().await;
    let gone = "DELETE FROM sessions";
    world.store.execute_for_test(gone).await.unwrap();
    assert!(world.home.take_incidents(&world.store).await.is_err());
}

/// Nothing is applied for it any more, so nobody could wait for that.
#[tokio::test]
async fn a_deleted_session_does_not_keep_the_incidents() {
    let world = World::new().await;
    let commit = world.commit(1..2, vec![opened(1)]).await;
    world.stored(&commit).await.unwrap();
    let delete = "UPDATE sessions SET deleted_at_ms=1";
    world.store.execute_for_test(delete).await.unwrap();
    world.home.take_incidents(&world.store).await.unwrap();
}

/// A row can commit with its incident while the incidents move back, because the
/// rows do not wait for that.
#[tokio::test]
async fn an_incident_that_comes_during_the_way_back_refuses_it() {
    let world = World::new().await;
    world.home.take_incidents(&world.store).await.unwrap();
    let latch = SqliteWriteLatch::new("runtime_incidents::return");
    let back = latch.scope(world.store.return_incidents(&world.home.ledger));
    let commit = world.commit(1..2, vec![opened(1)]).await;
    let (back, stored) = tokio::join!(back, async {
        latch.reached().await;
        let stored = world.stored(&commit).await;
        latch.release();
        stored
    });
    assert_eq!(stored.unwrap(), 0);
    let refused = format!("{:#}", back.unwrap_err());
    assert!(refused.contains("the ledger has other"), "{refused}");
    assert!(world.store.rows_bring_incidents().await.unwrap());

    world
        .store
        .return_incidents(&world.home.ledger)
        .await
        .unwrap();
    let ids = "SELECT id FROM runtime_incidents";
    assert_eq!(world.store.texts(ids).await, ["i1"]);
    // Its row is applied again there, and the one after it is stored alone.
    let later = world.commit(2..3, vec![opened(2)]).await;
    world.stored(&later).await.unwrap();
    assert_eq!(world.states(), []);
}
