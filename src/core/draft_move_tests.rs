use super::{
    Hub, PERSON, PersistenceHealth, QueuedMessage, SessionOrigin, StoreReceiver, StoreSink,
    StoreWrite,
};
use crate::store::{Store, fixtures};
use serde_json::json;
use std::sync::Arc;

const A: &str = "source";
const B: &str = "destination";

struct Pair {
    hub: Hub,
    store: Store,
    writes: StoreReceiver,
    row: QueuedMessage,
    dir: tempfile::TempDir,
}

async fn open(dir: &std::path::Path) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.db").display());
    Store::connect(&url, dir.join("artifacts")).await.unwrap()
}

impl Pair {
    async fn new() -> Self {
        Self::at(tempfile::tempdir().unwrap()).await
    }

    async fn at(dir: tempfile::TempDir) -> Self {
        let store = open(dir.path()).await;
        store.migrate().await.unwrap();
        let (sink, mut writes) = StoreSink::channel(128, Arc::new(PersistenceHealth::default()));
        let hub = Hub::with_store(Some(sink));
        hub.set_residency_store(store.clone());
        for id in [A, B] {
            store.insert_session(&fixtures::session(id)).await.unwrap();
            hub.create_local_session(
                id.into(),
                "codex".into(),
                "/tmp".into(),
                id.into(),
                SessionOrigin::Web,
                false,
            );
        }
        hub.add_draft(
            A,
            "body".into(),
            vec![json!({"type":"image","mimeType":"image/png","url":"/api/artifacts/example.png"})],
            Some("client-id".into()),
            PERSON,
        );
        let row = hub.queue_and_drafts(A, |_| true).unwrap().1.remove(0);
        store
            .update_pending(A, &[], std::slice::from_ref(&row))
            .await
            .unwrap();
        while writes.try_recv().is_ok() {}
        Self {
            hub,
            store,
            writes,
            row,
            dir,
        }
    }

    async fn begin(&mut self) -> (tokio::task::JoinHandle<Result<(), String>>, u64) {
        let hub = self.hub.clone();
        let id = self.row.id.clone();
        let task = tokio::spawn(async move { hub.move_draft(A, &id, B, PERSON).await });
        let write = tokio::time::timeout(std::time::Duration::from_secs(3), self.writes.recv())
            .await
            .unwrap()
            .unwrap();
        let StoreWrite::Barrier {
            ack_id: Some(n), ..
        } = write
        else {
            panic!("expected barrier")
        };
        self.visible(A);
        for sid in [A, B] {
            assert!(
                self.hub
                    .fence_for_actor(sid)
                    .unwrap()
                    .reasons
                    .contains(&"draft_activation")
            );
        }
        (task, n)
    }

    async fn move_one(&mut self) -> Result<(), String> {
        let (task, n) = self.begin().await;
        self.hub.inner.store_acks.complete(n, Ok(true));
        task.await.unwrap()
    }

    async fn restart(self, expected: &str) {
        self.visible(expected);
        let Self {
            hub,
            store,
            writes,
            row,
            dir,
        } = self;
        drop((hub, store, writes));
        check_store(dir.path(), expected, &json!(row)).await;
    }
}

async fn check_store(dir: &std::path::Path, expected: &str, row: &serde_json::Value) {
    let rows = open(dir).await.load_all().await.unwrap();
    let found: Vec<_> = rows
        .iter()
        .flat_map(|s| {
            assert!(s.queue.is_empty());
            s.drafts
                .iter()
                .map(|draft| (s.meta.id.as_str(), json!(draft)))
        })
        .collect();
    assert_eq!(found, vec![(expected, row.clone())]);
}

#[cfg(unix)]
#[tokio::test]
async fn stop_after_first_commit() {
    use std::os::unix::process::ExitStatusExt;
    const DIR: &str = "MATRIX_DRAFT_TEST_DIR";
    if let Some(dir) = std::env::var_os(DIR) {
        let dir = std::path::PathBuf::from(dir);
        let mut pair = Pair::at(tempfile::tempdir_in(&dir).unwrap()).await;
        std::fs::write(dir.join("expected"), serde_json::to_vec(&pair.row).unwrap()).unwrap();
        pair.move_one().await.unwrap();
        panic!("missed stop");
    }
    for (point, place) in [
        ("between draft list updates", A),
        ("after draft pair commit", B),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let name = module_path!().split_once("::").unwrap().1;
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("{name}::stop_after_first_commit")])
            .env(DIR, dir.path())
            .env("MATRIX_TEST_KILL_AT", point)
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(9), "{point}");
        let db = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|p| p.unwrap().path())
            .find(|p| p.is_dir())
            .unwrap();
        let row =
            serde_json::from_slice(&std::fs::read(dir.path().join("expected")).unwrap()).unwrap();
        check_store(&db, place, &row).await;
    }
}

async fn one_owner_changed(id: &str) {
    let mut pair = Pair::new().await;
    let lock = pair.hub.pending_commit_lock(A).await;
    {
        let moving = pair.hub.move_draft(A, &pair.row.id, B, PERSON);
        tokio::pin!(moving);
        assert!(futures::poll!(&mut moving).is_pending());
        pair.hub.show_actor(id, None);
        drop(lock);
        assert!(moving.await.is_err());
        assert!(pair.writes.try_recv().is_err());
        pair.hub.lift_actor_fence(id);
    }
    pair.visible(A);
    let (task, n) = pair.begin().await;
    pair.store.fence_session_for_test(id).await.unwrap();
    pair.hub.inner.store_acks.complete(n, Ok(true));
    assert!(task.await.unwrap().is_err());
    pair.restart(A).await;
}

#[tokio::test]
async fn source_moves_to_actor() {
    one_owner_changed(A).await;
}

#[tokio::test]
async fn destination_moves_to_actor() {
    one_owner_changed(B).await;
}

#[tokio::test]
async fn second_save_refused() {
    let mut pair = Pair::new().await;
    rusqlite::Connection::open(pair.dir.path().join("main.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse_draft BEFORE UPDATE OF drafts ON sessions
            WHEN NEW.id='source' BEGIN SELECT RAISE(ABORT,'draft refused'); END",
        )
        .unwrap();
    assert!(pair.move_one().await.is_err());
    pair.restart(A).await;
}

impl Pair {
    fn visible(&self, expected: &str) {
        let rows: Vec<_> = [A, B]
            .into_iter()
            .flat_map(|id| {
                let (queue, drafts) = self.hub.queue_and_drafts(id, |_| true).unwrap();
                assert!(queue.is_empty());
                drafts.into_iter().map(move |row| (id, json!(row)))
            })
            .collect();
        assert_eq!(rows, vec![(expected, json!(self.row))]);
    }
}

#[tokio::test]
async fn full_writer_keeps_the_original() {
    let pair = Pair::new().await;
    let sink = pair.hub.inner.store_tx.as_ref().unwrap();
    while sink.send(StoreWrite::Barrier {
        session_id: None,
        beside_ledger: false,
        ack_id: None,
    }) {}
    assert!(
        pair.hub
            .move_draft(A, &pair.row.id, B, PERSON)
            .await
            .is_err()
    );
    pair.restart(A).await;
}

#[tokio::test]
async fn lost_answer_keeps_a_visible_copy() {
    let mut pair = Pair::new().await;
    let (task, n) = pair.begin().await;
    pair.hub.inner.store_acks.cancel(n);
    assert!(task.await.unwrap().is_err());
    pair.visible(A);
    pair.restart(A).await;
}

#[tokio::test]
async fn editing_survives_a_refusal() {
    let mut pair = Pair::new().await;
    pair.hub.set_queue_editing(A, Some(pair.row.id.clone()));
    let (task, n) = pair.begin().await;
    pair.store.fence_session_for_test(B).await.unwrap();
    pair.hub.inner.store_acks.complete(n, Ok(true));
    assert!(task.await.unwrap().is_err());
    pair.visible(A);
    assert_eq!(pair.hub.editing_id(A), Some(pair.row.id.clone()));
    pair.restart(A).await;
}

#[tokio::test]
async fn scheduled_body_has_one_home_after_stop() {
    let mut pair = Pair::new().await;
    pair.row.schedule =
        Some(serde_json::from_value(json!({"fire_at_ms":4_000_000_000_000_i64})).unwrap());
    pair.hub.inner.sessions.lock().get_mut(A).unwrap().drafts[0] = pair.row.clone();
    pair.store
        .update_pending(A, &[], std::slice::from_ref(&pair.row))
        .await
        .unwrap();
    use crate::scheduler::ScheduleCmd;
    let (tx, mut timers) = tokio::sync::mpsc::channel(4);
    pair.hub.set_scheduler_tx(tx);
    let (tx, mut prompts) = tokio::sync::mpsc::channel(4);
    pair.hub.set_dispatch_tx(tx);
    pair.move_one().await.unwrap();
    assert!(
        matches!(timers.try_recv(), Ok(ScheduleCmd::CancelDraft { session_id, draft_id }) if session_id == A && draft_id == pair.row.id)
    );
    assert!(
        matches!(timers.try_recv(), Ok(ScheduleCmd::ArmDraft { session_id, draft_id, fire_at_ms: 4_000_000_000_000 }) if session_id == B && draft_id == pair.row.id)
    );
    assert!(timers.try_recv().is_err());
    assert!(prompts.try_recv().is_err());
    pair.restart(B).await;
}

#[tokio::test]
async fn repeat_same_move_has_one_commit() {
    let mut pair = Pair::new().await;
    pair.hub.set_queue_editing(A, Some(pair.row.id.clone()));
    pair.move_one().await.unwrap();
    assert_eq!(pair.hub.editing_id(A), None);
    pair.hub
        .move_draft(A, &pair.row.id, B, PERSON)
        .await
        .unwrap();
    assert!(pair.writes.try_recv().is_err());

    pair.restart(B).await;
}

#[tokio::test]
async fn disconnected_client_does_not_cancel_publication() {
    let mut pair = Pair::new().await;
    let (task, n) = pair.begin().await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    pair.hub.inner.store_acks.complete(n, Ok(true));
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while pair.hub.queue_and_drafts(B, |_| true).unwrap().1.is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    pair.restart(B).await;
}

#[tokio::test]
async fn overdue_draft_fires_only_at_destination_once() {
    let mut pair = Pair::new().await;
    pair.row.schedule = Some(serde_json::from_value(json!({"fire_at_ms":1})).unwrap());
    pair.hub.inner.sessions.lock().get_mut(A).unwrap().drafts[0] = pair.row.clone();
    pair.store
        .update_pending(A, &[], std::slice::from_ref(&pair.row))
        .await
        .unwrap();
    let (task, n) = pair.begin().await;
    pair.hub.fire_scheduled_draft_at(A, &pair.row.id, Some(1));
    pair.hub.inner.store_acks.complete(n, Ok(true));
    task.await.unwrap().unwrap();
    pair.visible(B);
    check_store(pair.dir.path(), B, &json!(pair.row)).await;
    for sid in [A, B, B] {
        pair.hub.fire_scheduled_draft_at(sid, &pair.row.id, Some(1));
    }
    let sessions = pair.hub.inner.sessions.lock();
    assert!(sessions[A].queue.is_empty() && sessions[A].drafts.is_empty());
    assert!(sessions[B].drafts.is_empty());
    assert_eq!(sessions[B].queue.len(), 1);
    assert_eq!(sessions[B].queue[0].text, pair.row.text);
    assert_eq!(sessions[B].queue[0].content, pair.row.content);
}

#[tokio::test]
async fn concurrent_edits_save_only_after_the_pair() {
    let mut pair = Pair::new().await;
    let _receipts = pair.hub.show_stored_rows_only();
    let (task, n) = pair.begin().await;
    for sid in [A, B] {
        pair.hub.add_draft(sid, sid.into(), vec![], None, PERSON);
    }
    assert!(pair.writes.try_recv().is_err());
    pair.visible(A);
    pair.hub.inner.store_acks.complete(n, Ok(true));
    task.await.unwrap().unwrap();
    pair.visible(B);
    check_store(pair.dir.path(), B, &json!(pair.row)).await;
    for sid in [A, B] {
        let StoreWrite::UpdatePending {
            session_id,
            queue,
            drafts,
            ..
        } = pair.writes.try_recv().unwrap()
        else {
            panic!("expected deferred save")
        };
        assert_eq!(session_id, sid);
        assert!(queue.is_empty());
        assert_eq!(drafts[0].text, sid);
        if sid == A {
            assert_eq!(drafts.len(), 1);
        } else {
            assert_eq!(drafts.len(), 2);
            assert_eq!(json!(drafts[1]), json!(pair.row));
        }
    }
    assert!(pair.writes.try_recv().is_err());
}
