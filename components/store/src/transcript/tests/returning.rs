//! The way back into the main Store, after the ledger got rows of its own.

use std::collections::HashMap;

use serde_json::json;

use super::import::Old;
use super::lineage::{NEXT, PARENT, edge, rows};
use super::{text, turn_end};
use crate::agent_model::Event;
use crate::model::Envelope;
use crate::session_import;
use crate::store::Store;
use crate::store::fixtures::{SqliteWriteLatch, TranscriptHome, session};
use crate::store::session_export::Refusal;
use crate::store::transcripts::Find;
use crate::transcript::import::{Pace, Returned, Returning, Unsealed, copies, drop_copy, is_moved};
use crate::transcript::sqlite;
use crate::transcript::writer::Change;
use crate::transcript_anchors::{SUBAGENT_UPDATE, anchor_key};

struct World {
    old: Old,
    home: TranscriptHome,
}

fn child(state: &str) -> Event {
    let update = json!({"sessionUpdate": SUBAGENT_UPDATE, "sessionId": "c", "state": state});
    Event::Update { update }
}

impl World {
    /// The parent has moved, and its old rows say something else since.
    async fn new() -> Self {
        let old = Old::new().await;
        let home = TranscriptHome::new(&old.store).await;
        for id in [PARENT, "fork"] {
            old.store.insert_session(&session(id)).await.unwrap();
        }
        let next = HashMap::from([(PARENT.to_owned(), NEXT)]);
        old.store.upsert_event_batch(&rows(), &next).await.unwrap();
        home.take(&old.store, PARENT, &[("w", 7)]).await;
        let spoil = "UPDATE events SET payload='{}' WHERE seq%2=0; DELETE FROM events WHERE seq=(SELECT max(seq) FROM events);
                     INSERT INTO events(session_id,seq,ts_ms,payload) VALUES('parent',900,1,'{}')";
        old.db.execute_batch(spoil).unwrap();
        Self { old, home }
    }

    fn store(&self) -> &Store {
        &self.old.store
    }

    /// As the writer of moved sessions does it.
    async fn append(&self, events: Vec<Event>) {
        let mut seq = self.end().await;
        let events = events.into_iter().map(|event| {
            seq += 1;
            Envelope {
                session_id: PARENT.to_owned(),
                seq: seq - 1,
                event,
                cmid: None,
            }
        });
        self.home.append(PARENT, events.collect()).await;
        self.apply().await;
    }

    async fn end(&self) -> u64 {
        let head = self.store().transcript_head(PARENT).await.unwrap();
        head.unwrap().next_seq
    }

    async fn apply(&self) {
        while let Some(new) = self.store().new_rows(PARENT).await.unwrap() {
            let settled = self.store().settle_new_rows(PARENT, &new, &[], 1, false);
            settled.await.unwrap();
        }
    }

    async fn shown(&self) -> Vec<(u64, i64, String)> {
        let mut transcript = self.store().transcript(PARENT).await.unwrap();
        let rows = transcript.find(&Find::default()).await.unwrap().into_iter();
        rows.map(|row| (row.seq, row.at_ms, row.payload.to_string()))
            .collect()
    }

    async fn begin(&self) -> Returning {
        let returning =
            Returning::begin(&Pace::default(), self.store(), &self.home.ledger, PARENT).await;
        returning.unwrap().unwrap()
    }

    async fn give_back(&self) -> Result<Returned, Unsealed> {
        let mut returning = self.begin().await;
        assert!(returning.catch_up(None).await.unwrap());
        returning.settle().await
    }

    fn moved(&self) -> bool {
        self.home.ledger.read(|db| is_moved(db, PARENT)).unwrap()
    }

    async fn marks(&self) -> Vec<String> {
        let marks = "SELECT key || value FROM settings WHERE key LIKE 'transcript_ledger:%:parent' \
                     ORDER BY key";
        self.store().texts(marks).await
    }
}

const RETURNED: &str = "transcript_ledger:returned:parenttrue";
const MOVED: &str = "transcript_ledger:session:parent\"moved\"";
const MOVING: &str = "transcript_ledger:session:parent\"moving\"";

#[tokio::test]
async fn a_transcript_comes_back_with_the_rows_that_came_later() {
    let world = World::new().await;
    let large = "x".repeat(sqlite::LARGE_ROW);
    world.append(vec![child("running"), text(&large)]).await;
    let mut returning = world.begin().await;
    // The session goes on meanwhile: new rows, and an old one gets longer.
    world
        .append(vec![turn_end(), text(&large), child("completed")])
        .await;
    world.append(vec![turn_end()]).await;
    assert!(!returning.catch_up(Some(1_000)).await.unwrap());
    assert!(returning.catch_up(None).await.unwrap());
    assert!(
        returning.catch_up(Some(0)).await.unwrap(),
        "nothing is left"
    );
    let (before, end) = (world.shown().await, world.end().await);
    let anchor = {
        let Event::Update { update } = child("running") else {
            unreachable!()
        };
        anchor_key(&update).unwrap()
    };
    let anchored = world.store().transcript_anchor(PARENT, &anchor).await;
    let anchored = anchored.unwrap();
    assert!(anchored.is_some());

    let returned = returning.settle().await.unwrap();
    assert_eq!(returned.rows, u64::try_from(before.len()).unwrap());
    assert!(!world.moved());
    assert_eq!(world.shown().await, before);
    assert_eq!(world.end().await, end);
    assert_eq!(
        world
            .store()
            .transcript_anchor(PARENT, &anchor)
            .await
            .unwrap(),
        anchored
    );
    assert_eq!(world.marks().await, [RETURNED]);
    let again = Returning::begin(&Pace::default(), world.store(), &world.home.ledger, PARENT).await;
    assert!(again.unwrap().is_none());

    // What the ledger still has goes, and the collector of images works then.
    let ledger = &world.home.ledger;
    assert_eq!(ledger.read(copies).unwrap(), [PARENT]);
    assert!(ledger.read(sqlite::images).is_err());
    for _ in 0..2 {
        drop_copy(&Pace::default(), ledger, PARENT).await.unwrap();
        for table in [
            "core_transcript_sessions",
            "core_transcript_rows",
            "core_objects",
        ] {
            let rows = world
                .home
                .pairs(&format!("SELECT '', count(*)||'' FROM {table}"));
            assert_eq!(rows[0].1, "0", "{table}");
        }
    }
    assert!(ledger.read(sqlite::images).unwrap().is_empty());

    // The main Store writes again, and the session can move once more.
    let row = Envelope {
        session_id: PARENT.to_owned(),
        seq: end,
        event: turn_end(),
        cmid: None,
    };
    let next = HashMap::from([(PARENT.to_owned(), end + 1)]);
    world
        .store()
        .upsert_event_batch(&[row], &next)
        .await
        .unwrap();
    let before = world.shown().await;
    assert_eq!(before.len(), usize::try_from(returned.rows).unwrap() + 1);
    world.home.take(world.store(), PARENT, &[]).await;
    assert!(world.moved());
    assert_eq!(world.marks().await, [MOVED]);
    assert_eq!(world.shown().await, before);
    // Dropping a copy does nothing to a session that the ledger keeps.
    drop_copy(&Pace::default(), ledger, PARENT).await.unwrap();
    assert_eq!(world.shown().await, before);
}

/// The process stops at both sides of the commit that decides.
#[tokio::test]
async fn a_stop_during_the_return_leaves_the_transcript_with_one() {
    for (cut, back) in [
        ("transcript::returning", false),
        ("transcript::returned", true),
    ] {
        let world = World::new().await;
        world.append(vec![text("later"), turn_end()]).await;
        let before = world.shown().await;
        let returning = world.begin().await;
        let latch = SqliteWriteLatch::new(cut);
        let task = {
            let latch = latch.clone();
            tokio::spawn(async move { latch.scope(returning.settle()).await })
        };
        latch.reached().await;
        // Readers find it, and nobody clears it or makes a fork of it.
        assert_eq!(world.shown().await, before, "{cut}");
        let clear = world
            .store()
            .clear_conversation(PARENT, 0, None, None, None);
        assert!(clear.await.is_err(), "{cut}");
        task.abort();
        assert!(task.await.is_err());

        for _ in 0..2 {
            world.store().settle_transcript_marks().await.unwrap();
            assert_eq!(world.moved(), !back, "{cut}");
            let mark = if back { RETURNED } else { MOVED };
            assert_eq!(world.marks().await, [mark]);
            assert_eq!(world.shown().await, before, "{cut}");
        }
        if !back {
            world.give_back().await.unwrap();
            assert_eq!(world.shown().await, before);
        }
    }
}

/// The process stops while the transcript moves again and its return is forgotten.
#[tokio::test]
async fn a_stop_while_the_second_move_is_marked_forgets_the_return() {
    let world = World::new().await;
    world.give_back().await.unwrap();
    drop_copy(&Pace::default(), &world.home.ledger, PARENT)
        .await
        .unwrap();
    let latch = SqliteWriteLatch::new("transcript::moved_mark");
    {
        let again = latch.scope(world.home.take(world.store(), PARENT, &[]));
        tokio::select! {
            () = again => panic!("the move did not stop"),
            () = latch.reached() => {}
        }
    }
    assert!(world.moved());
    assert_eq!(world.marks().await, [RETURNED, MOVING]);
    world.store().settle_transcript_marks().await.unwrap();
    assert_eq!(world.marks().await, [MOVED]);
}

/// What a stop of an earlier release left does not keep the session from moving.
#[tokio::test]
async fn a_start_forgets_a_return_from_before_the_last_move() {
    let world = World::new().await;
    let store = world.store();
    let left = "INSERT INTO settings(key,value) VALUES
                ('transcript_ledger:returned:parent','true'),
                ('transcript_ledger:returned:fork','true')";
    world.old.db.execute(left, []).unwrap();
    assert_eq!(world.marks().await, [RETURNED, MOVED]);
    let unknown = async || {
        let stored = store.stored_session(PARENT).await.unwrap().unwrap();
        let refusals = session_import::refusals(&stored);
        refusals
            .iter()
            .any(|refusal| matches!(refusal, Refusal::UnknownSetting(_)))
    };
    assert!(unknown().await);
    for _ in 0..2 {
        store.settle_transcript_marks().await.unwrap();
        assert_eq!(world.marks().await, [MOVED]);
        assert!(!unknown().await);
        // The other one is with the main Store, and an older ledger must not take it.
        let fork = "SELECT value FROM settings WHERE key='transcript_ledger:returned:fork'";
        assert_eq!(store.texts(fork).await, ["true"]);
    }
}

#[tokio::test]
async fn what_is_not_applied_or_not_copied_stays_in_the_ledger() {
    let world = World::new().await;
    let kept = |returned: Result<_, Unsealed>, why: &str| {
        let Err(Unsealed::Kept(error)) = returned else {
            panic!("{returned:?}");
        };
        assert!(format!("{error:#}").contains(why), "{error:#}");
        assert!(world.moved());
    };
    // The main Store has not heard of the last row.
    let row = Envelope {
        session_id: PARENT.to_owned(),
        seq: NEXT,
        event: turn_end(),
        cmid: None,
    };
    world.home.append(PARENT, vec![row]).await;
    kept(world.give_back().await, "has applied the events before");
    world.apply().await;
    // It was not copied.
    let returning = world.begin().await;
    world.append(vec![turn_end()]).await;
    kept(returning.settle().await, "were copied");
    // Somebody deleted an old row, or the disk lost it.
    let returning = world.begin().await;
    let gone = "DELETE FROM events WHERE seq=(SELECT min(seq) FROM events)";
    world.old.db.execute(gone, []).unwrap();
    kept(returning.settle().await, "were copied");
    // The main Store refuses the first of its two commits.
    let stop = "CREATE TRIGGER stop BEFORE UPDATE ON settings WHEN new.value='\"returning\"'
                BEGIN SELECT RAISE(ABORT, 'full'); END";
    world.old.db.execute_batch(stop).unwrap();
    kept(world.give_back().await, "full");
    assert_eq!(world.marks().await, [MOVED]);
    world.old.db.execute_batch("DROP TRIGGER stop").unwrap();
    let before = world.shown().await;
    world.give_back().await.unwrap();
    assert_eq!(world.shown().await, before);
}

#[tokio::test]
async fn forks_show_the_same_rows_after_a_return() {
    let world = World::new().await;
    let freeze = Change::Freeze { before_seq: 9 };
    assert!(world.home.change(PARENT, freeze).await);
    let store = world.store();
    store.upsert_lineage_edge(&edge("fork", 9)).await.unwrap();
    let shown = async || {
        let above = store.child_display_lineage("fork").await.unwrap();
        let page = store
            .lineage_history_page(&above.hops[0], u64::MAX, 100)
            .await;
        serde_json::to_string(&page.unwrap().events).unwrap()
    };
    let before = shown().await;
    assert_eq!(world.give_back().await.unwrap().freeze_floor, 9);
    assert_eq!(shown().await, before);
    drop_copy(&Pace::default(), &world.home.ledger, PARENT)
        .await
        .unwrap();
    assert_eq!(shown().await, before);

    // The fork comes back alone: its parent keeps the rows for it.
    let world = World::new().await;
    let store = world.store();
    let freeze = Change::Freeze { before_seq: 9 };
    assert!(world.home.change(PARENT, freeze).await);
    store.upsert_lineage_edge(&edge("fork", 9)).await.unwrap();
    world.home.take(store, "fork", &[]).await;
    let ledger = &world.home.ledger;
    let returning = Returning::begin(&Pace::default(), store, ledger, "fork")
        .await
        .unwrap();
    returning.unwrap().settle().await.unwrap();
    drop_copy(&Pace::default(), ledger, "fork").await.unwrap();
    let holds = "SELECT session_id, fork_id FROM core_transcript_forks";
    let hold = (PARENT.to_owned(), "fork".to_owned());
    assert_eq!(world.home.pairs(holds), [hold]);
    assert_eq!(store.settle_fork_holds(None).await.unwrap(), 0);
}

#[tokio::test]
async fn a_clear_comes_first_and_its_rows_stay_with_their_fork() {
    let world = World::new().await;
    let store = world.store();
    let clear = store.clear_conversation(PARENT, 0, None, None, None);
    clear.await.unwrap();
    let pending = Returning::begin(&Pace::default(), store, &world.home.ledger, PARENT).await;
    let pending = pending.err().unwrap();
    assert!(format!("{pending:#}").contains("being cleared"));
    assert!(
        world
            .home
            .change(PARENT, Change::Clear { from: NEXT })
            .await
    );
    store.finish_clear(PARENT, NEXT).await.unwrap();
    world.append(vec![text("after"), turn_end()]).await;
    let before = world.shown().await;
    assert_eq!(before.len(), 2);
    assert_eq!(world.give_back().await.unwrap().rows, 2);
    assert_eq!(world.shown().await, before);

    // With a fork that shows cleared rows there is no way back.
    let world = World::new().await;
    let store = world.store();
    let freeze = Change::Freeze { before_seq: 9 };
    assert!(world.home.change(PARENT, freeze).await);
    store.upsert_lineage_edge(&edge("fork", 9)).await.unwrap();
    let clear = store.clear_conversation(PARENT, 0, None, None, None);
    clear.await.unwrap();
    assert!(
        world
            .home
            .change(PARENT, Change::Clear { from: NEXT })
            .await
    );
    store.finish_clear(PARENT, NEXT).await.unwrap();
    let refused = world.give_back().await.unwrap_err();
    assert!(refused.to_string().contains("before a Clear"), "{refused}");
    assert!(world.moved());
}

/// The ledger is restored from a backup of before the return.
#[tokio::test]
async fn an_older_ledger_does_not_take_a_returned_session_again() {
    let world = World::new().await;
    world.give_back().await.unwrap();
    let before = world.shown().await;
    let db = rusqlite::Connection::open(world.home.path().join("home.sqlite3")).unwrap();
    let older = format!("UPDATE core_transcript_sessions SET importing=0,next_seq={NEXT}");
    db.execute(&older, []).unwrap();
    for _ in 0..2 {
        let shown = world.store().transcript(PARENT).await;
        let error = format!("{:#}", shown.err().unwrap());
        assert!(error.contains("transcript_unavailable"), "{error}");
        world.store().settle_transcript_marks().await.unwrap();
        assert_eq!(world.marks().await, [RETURNED]);
    }
    // Without that ledger the main Store has everything.
    db.execute("UPDATE core_transcript_sessions SET importing=1", [])
        .unwrap();
    assert_eq!(world.shown().await, before);
}
