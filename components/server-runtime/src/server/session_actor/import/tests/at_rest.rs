//! The purge of a session with a real actor. Whatever is open keeps it.
use std::time::Duration;

use super::*;
use crate::{
    matrix_session_rules::session::{Sent, Stage},
    server::session_actor::import::at_rest::{Row, refusals},
    session_folders::FolderActor,
    store::session_lineage::{
        moved_purge::{PurgeTables, Tx, fixtures},
        worktree_deletions::Evidence,
    },
};

const TRASHED: i64 = 7;
const ROW: Row = Row {
    deleted: true,
    trashed_at_ms: Some(TRASHED),
};

impl Desk {
    fn machine(&self, workers: &[&str]) {
        let workers = workers.iter().map(|state| worker(S, state)).collect();
        let runtime = RemoteRuntime::for_test(self.hub.clone(), workers);
        runtime.connect_for_test();
        self.router.install("local".into(), runtime);
    }

    async fn against(&self) -> Vec<&'static str> {
        reasons(&self.moves().at_rest(S).await.unwrap_err())
    }

    async fn at_rest(&self) -> i64 {
        self.moves().at_rest(S).await.unwrap()
    }

    async fn purge(&self, revision: i64) -> Result<bool> {
        let rest = move |_: &Tx<'_>, _| Ok(revision);
        tokio::time::sleep(Duration::from_millis(200)).await;
        self.store.purge_moved(self.host.ledger(), S, 3, rest).await
    }
}

/// An actor has the session, which went into the Trash and was deleted long ago.
async fn deleted() -> Desk {
    let desk = Desk::new(Seed {
        drafts: vec![draft("d1", None)],
        ..Seed::default()
    })
    .await;
    desk.host.ledger().install_core::<PurgeTables>().unwrap();
    // The purge keeps a session whose transcript it cannot read.
    let empty = |tx: &CoreTx<'_, TranscriptTables>| {
        let empty = "INSERT INTO core_transcript_sessions(session_id,next_seq,projection)
             VALUES(?,0,'{}')";
        Ok(tx.execute(empty, [S])?)
    };
    let ledger = desk.host.ledger();
    ledger.core(WriteClass::Command, empty).await.unwrap();
    let home = desk.directory().join("home");
    desk.store.locate_transcripts(home).await.unwrap();
    desk.machine(&["exited"]);
    desk.hub.set_status(S, Status::Exited, None);
    let gone = [S.to_owned()];
    (desk.hub)
        .trash_items(&FolderActor::local(), &[], &gone, TRASHED)
        .unwrap();
    desk.moves().to_actor(S).await.unwrap();
    assert_eq!(desk.against().await, ["in_the_hub", "not_deleted"]);
    desk.flushed().await;
    desk.sql("UPDATE sessions SET deleted_at_ms=8").await;
    assert_eq!(desk.against().await, ["in_the_hub"]);
    desk.hub.detach_session(S);
    // It worked in place.
    let state = |tx: &CoreTx<'_, SessionTables>| {
        let state = fixtures::State {
            machine: "local",
            cwd: "/work",
            source: "",
            native: "native",
        };
        fixtures::put(tx, S, &state)
    };
    ledger.core(WriteClass::Command, state).await.unwrap();
    desk.store.purges_for_test(&desk.directory());
    desk
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_session_at_rest_is_purged_with_its_actor() {
    let mut desk = deleted().await;
    let revision = desk.at_rest().await;
    // Any turn since then, also one that changes little.
    desk.give(Rule::Pause { on: true }, None).await.unwrap();
    let refused = desk.purge(revision).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(desk.owned().is_some());
    let revision = desk.at_rest().await;
    assert!(desk.purge(revision).await.unwrap());
    assert_eq!(desk.owned(), None);
    assert_eq!(
        desk.store.worktree_deletion(S).await.unwrap(),
        Evidence::Kept
    );
    assert!(desk.store.stored_session(S).await.unwrap().is_none());
    assert!(desk.moves().at_rest(S).await.is_err());
    assert!(desk.give(Rule::Pause { on: false }, None).await.is_err());
    desk.nothing_left();
    desk.end().await;
}

#[tokio::test]
async fn what_is_open_outside_the_actor_keeps_a_deleted_session() {
    let desk = deleted().await;
    desk.at_rest().await;
    desk.machine(&["running"]);
    assert_eq!(desk.against().await, ["worker_busy"]);
    desk.machine(&[]);
    desk.at_rest().await;
    let runtime = desk.router.runtime("local").unwrap();
    runtime.stop(S);
    assert_eq!(desk.against().await, ["command_on_its_way"]);
    desk.router.remove("local");
    assert_eq!(desk.against().await, ["worker_unknown"]);
    desk.machine(&[]);
    // It was restored and went there again, or the row is from an older copy.
    desk.sql("UPDATE sessions SET trashed_at_ms=6").await;
    assert_eq!(desk.against().await, ["trash"]);
    desk.sql("UPDATE sessions SET trashed_at_ms=NULL").await;
    assert_eq!(desk.against().await, ["trash"]);
    desk.end().await;
}

#[tokio::test]
async fn what_is_open_in_the_actor_keeps_a_deleted_session() {
    let desk = deleted().await;
    let state = desk.state();
    let found = |state: &State, row| -> Vec<_> {
        let found = refusals(state, row);
        found.iter().map(Refusal::name).collect()
    };
    assert!(found(&state, ROW).is_empty());
    let deleted = false;
    assert_eq!(found(&state, Row { deleted, ..ROW }), ["not_deleted"]);
    type Change = fn(&mut State);
    let changes: [(Change, &[&str]); 9] = [
        (|it| it.trash.trashed = None, &["trash"]),
        (|it| it.trash.moving = true, &["trash"]),
        (|it| it.restored = true, &["trash"]),
        (|it| it.status = RuleStatus::Running, &["worker_unknown"]),
        (|it| it.status = RuleStatus::Busy, &["turn"]),
        (|it| it.clear = Some("c".into()), &["clear_pending"]),
        (|it| it.reserved_by = Some("op".into()), &["reserved"]),
        // It may have arrived, and one that went back to a draft may go.
        (
            |it| {
                it.sent = Some(Sent {
                    item: it.drafts[0].clone(),
                    epoch: 1,
                    stage: Stage::Unconfirmed,
                    requested: false,
                    cancelled: false,
                    over: false,
                    shown: false,
                });
            },
            &["prompt_in_flight"],
        ),
        (
            |it| it.trash.trashed.as_mut().unwrap().at_ms = 8,
            &["trash"],
        ),
    ];
    for (change, expected) in changes {
        let mut state = state.clone();
        change(&mut state);
        assert_eq!(found(&state, ROW), expected);
    }
    desk.end().await;
}
