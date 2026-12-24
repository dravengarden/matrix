//! A move while the Hub goes on writing.

use std::collections::HashMap;

use serde_json::json;

use super::import::{Old, small};
use super::{directory, open_home, text, turn_end};
use crate::actor_ledger::Ledger;
use crate::agent_model::Event;
use crate::model::Envelope;
use crate::store::Store;
use crate::store::transcripts::Find;
use crate::transcript::import::{Handover, Moving, Unsealed, is_moved};
use crate::transcript_anchors::{AnchorWrite, SUBAGENT_UPDATE, anchor_key};

struct Home {
    old: Old,
    ledger: Ledger,
    _dir: tempfile::TempDir,
}

impl Home {
    /// With the session "s" of four rows.
    async fn new() -> Self {
        let (old, dir) = (Old::new().await, directory());
        let ledger = Ledger::start(open_home(dir.path()));
        let home = dir.path().to_owned();
        old.store.locate_transcripts(home).await.unwrap();
        small(&old, "s").await;
        Self {
            old,
            ledger,
            _dir: dir,
        }
    }

    async fn begin(&self) -> Moving {
        let moving = Moving::begin(&self.old.gate, &self.old.store, &self.ledger, "s").await;
        moving.unwrap().unwrap()
    }

    fn is_moved(&self) -> bool {
        self.ledger.read(|db| is_moved(db, "s")).unwrap()
    }

    /// As the store writer does.
    async fn write(&self, rows: &[(u64, Event)], anchors: &[AnchorWrite]) {
        let rows = rows.iter().map(|(seq, event)| Envelope {
            session_id: "s".to_owned(),
            seq: *seq,
            event: event.clone(),
            cmid: None,
        });
        let rows: Vec<_> = rows.collect();
        let next = rows.iter().map(|row| row.seq + 1).max().unwrap_or(0);
        let next = HashMap::from([("s".to_owned(), next)]);
        let write = self
            .old
            .store
            .upsert_event_batch_with_anchors(&rows, &next, anchors, &[]);
        write.await.unwrap();
    }
}

async fn shown(store: &Store) -> Vec<(u64, i64, String)> {
    let mut transcript = store.transcript("s").await.unwrap();
    let rows = transcript.find(&Find::default()).await.unwrap().into_iter();
    rows.map(|row| (row.seq, row.at_ms, row.payload.to_string()))
        .collect()
}

fn child(state: &str) -> Event {
    let update = json!({"sessionUpdate": SUBAGENT_UPDATE, "sessionId": "c", "state": state});
    Event::Update { update }
}

fn anchor(seq: u64, rebase: bool) -> AnchorWrite {
    let Event::Update { update } = child("running") else {
        unreachable!()
    };
    AnchorWrite {
        session_id: "s".to_owned(),
        key: anchor_key(&update).unwrap(),
        seq,
        rebase,
    }
}

#[tokio::test]
async fn what_the_hub_writes_during_a_move_comes_along() {
    let home = Home::new().await;
    home.write(&[(3, child("running"))], &[anchor(3, false)])
        .await;
    let mut moving = home.begin().await;
    // Only one move at a time looks at the changes.
    let second = Moving::begin(&home.old.gate, &home.old.store, &home.ledger, "s").await;
    assert!(second.is_err_and(|error| error.to_string().contains("copied already")));

    // An old row changes, new ones come, and an anchor goes to a new row.
    let long = "x".repeat(10_000);
    home.write(
        &[
            (2, text("rewritten")),
            (4, text(&long)),
            (5, child("completed")),
        ],
        &[anchor(5, true)],
    )
    .await;
    assert!(!moving.catch_up(Some(5_000)).await.unwrap());
    assert!(!home.is_moved());
    assert!(moving.catch_up(None).await.unwrap());
    home.write(&[(4, text("shorter")), (6, turn_end())], &[])
        .await;
    assert!(moving.catch_up(Some(5_000)).await.unwrap());
    assert!(moving.catch_up(Some(0)).await.unwrap(), "nothing is left");

    let before = shown(&home.old.store).await;
    let copied = moving.seal(Handover::default(), 9).await.unwrap();
    assert_eq!((copied.rows, copied.end), (7, 7));
    assert!(home.is_moved());
    let spoil = "UPDATE events SET payload='{}'";
    home.old.db.execute(spoil, []).unwrap();
    assert_eq!(shown(&home.old.store).await, before);
    let anchors = home.ledger.read(|db| {
        let sql = "SELECT group_concat(seq) FROM core_transcript_rows WHERE anchor_key IS NOT NULL";
        Ok(db.query_row(sql, [], |row| row.get::<_, String>(0))?)
    });
    assert_eq!(anchors.unwrap(), "5", "the old row gave its anchor up");
}

#[tokio::test]
async fn a_change_that_was_not_taken_over_stops_the_move() {
    let home = Home::new().await;
    let kept = |moved: Result<_, Unsealed>| {
        assert!(matches!(moved, Err(Unsealed::Kept(_))), "{moved:?}");
        assert!(!home.is_moved());
    };
    // Both a row that is new, and an old one with other content.
    for row in [(3, text("new")), (2, text("other"))] {
        let moving = home.begin().await;
        home.write(&[row], &[]).await;
        kept(moving.seal(Handover::default(), 9).await);
        assert!(shown(&home.old.store).await.len() > 2);
    }
    // One that no writer of the Store told about.
    let moving = home.begin().await;
    let gone = "DELETE FROM events WHERE seq=0";
    home.old.db.execute(gone, []).unwrap();
    kept(moving.seal(Handover::default(), 9).await);
    // Only updates may change later. A write that ended late, with a row that was
    // copied already, changes nothing.
    let mut moving = home.begin().await;
    home.write(&[(1, turn_end())], &[]).await;
    assert!(moving.catch_up(None).await.unwrap());
    let other = Event::TurnEnd {
        stop_reason: "cancelled".into(),
        usage: None,
    };
    home.write(&[(1, other)], &[]).await;
    assert!(moving.catch_up(None).await.is_err());
    drop(moving);

    let mut moving = home.begin().await;
    home.old.store.clear_events("s", 1).await.unwrap();
    let cleared = moving.catch_up(None).await.unwrap_err();
    assert!(cleared.to_string().contains("cleared"), "{cleared:#}");
    drop(moving);
    // Begun anew, it moves what is there now.
    let mut moving = home.begin().await;
    assert!(moving.catch_up(Some(0)).await.unwrap());
    moving.seal(Handover::default(), 9).await.unwrap();
    assert!(home.is_moved());
    assert_eq!(shown(&home.old.store).await, []);
}
