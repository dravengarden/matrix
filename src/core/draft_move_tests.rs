use super::{Hub, PERSON, PersistenceHealth, QueuedMessage, SessionOrigin, StoreReceiver, StoreSink, StoreWrite};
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

async fn open(dir: &tempfile::TempDir) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.path().join("main.db").display());
    Store::connect(&url, dir.path().join("artifacts")).await.unwrap()
}

impl Pair {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = open(&dir).await;
        store.migrate().await.unwrap();
        let (sink, mut writes) = StoreSink::channel(128, Arc::new(PersistenceHealth::default()));
        let hub = Hub::with_store(Some(sink));
        hub.set_residency_store(store.clone());
        for id in [A,B] {
            store.insert_session(&fixtures::session(id)).await.unwrap();
            hub.create_local_session(id.into(), "codex".into(), "/tmp".into(), id.into(), SessionOrigin::Web, false);
        }
        hub.add_draft(A, "body".into(), vec![json!({"type":"image","mimeType":"image/png","url":"/api/artifacts/example.png"})], Some("client-id".into()), PERSON);
        let row = hub.queue_and_drafts(A, |_| true).unwrap().1.remove(0);
        store.update_pending(A, &[], std::slice::from_ref(&row)).await.unwrap();
        while writes.try_recv().is_ok() {}
        Self {hub,store,writes,row,dir}
    }

    fn move_one(&self) {
        self.hub.move_draft(A, &self.row.id, B, PERSON);
    }

    async fn apply(&mut self, first_only: bool) {
        while let Ok(write) = self.writes.try_recv() {
            if let StoreWrite::UpdatePending {session_id, queue, drafts,..} = write {
                if let Err(error) = self.store.update_pending(&session_id, &queue, &drafts).await {
                    assert!(crate::store::session_fence::is_fenced_session_error(&error), "{error:#}");
                }
                if first_only {break}
            }
        }
    }

    async fn restart(self, expected: &str) {
        let Self {hub, store, writes, row, dir} = self;
        drop((hub,store,writes));
        let rows = open(&dir).await.load_all().await.unwrap();
        let found: Vec<_> = rows.iter().flat_map(|s| {
            assert!(s.queue.is_empty());
            s.drafts.iter().map(|draft| (s.meta.id.as_str(),json!(draft)))
        }).collect();
        assert_eq!(found, vec![(expected,json!(row))]);
    }
}

#[tokio::test]
async fn stop_after_first_commit() {
    let mut pair = Pair::new().await;
    pair.move_one();
    pair.apply(true).await;
    pair.restart(B).await;
}

async fn one_owner_changed(id: &str) {
    let mut pair = Pair::new().await;
    pair.move_one();
    pair.store.fence_session_for_test(id).await.unwrap();
    pair.apply(false).await;
    pair.restart(A).await;
}

#[tokio::test]
async fn source_moves_to_actor() { one_owner_changed(A).await; }

#[tokio::test]
async fn destination_moves_to_actor() { one_owner_changed(B).await; }

#[tokio::test]
async fn second_save_refused() {
    let mut pair = Pair::new().await;
    rusqlite::Connection::open(pair.dir.path().join("main.db")).unwrap()
        .execute_batch("CREATE TRIGGER refuse_draft BEFORE UPDATE OF drafts ON sessions
            WHEN NEW.id='destination' BEGIN SELECT RAISE(ABORT,'draft refused'); END").unwrap();
    pair.move_one();
    let mut refused = false;
    while let Ok(write) = pair.writes.try_recv() {
        if let StoreWrite::UpdatePending {session_id,queue,drafts,..} = write {
            if let Err(error) = pair.store.update_pending(&session_id,&queue,&drafts).await {
                assert!(format!("{error:#}").contains("draft refused"));
                refused = true;
            }
        }
    }
    assert!(refused);
    pair.restart(A).await;
}

impl Pair {
    fn visible(&self, expected: &str) {
        let rows: Vec<_> = [A,B].into_iter().flat_map(|id| {
            let (queue,drafts) = self.hub.queue_and_drafts(id, |_| true).unwrap();
            assert!(queue.is_empty());
            drafts.into_iter().map(move |row| (id,json!(row)))
        }).collect();
        assert_eq!(rows, vec![(expected,json!(self.row))]);
    }
}

#[tokio::test]
async fn full_writer_keeps_the_original() {
    let pair = Pair::new().await;
    let sink = pair.hub.inner.store_tx.as_ref().unwrap();
    while sink.send(StoreWrite::Barrier {session_id:None,beside_ledger:false,ack_id:None}) {}
    pair.move_one();
    pair.visible(A);
    pair.restart(A).await;
}

#[tokio::test]
async fn lost_answer_keeps_a_visible_copy() {
    let mut pair = Pair::new().await;
    pair.move_one();
    pair.writes.close();
    while pair.writes.try_recv().is_ok() {}
    pair.visible(A);
    pair.restart(A).await;
}

#[tokio::test]
async fn editing_survives_a_refusal() {
    let mut pair = Pair::new().await;
    pair.hub.set_queue_editing(A, Some(pair.row.id.clone()));
    pair.move_one();
    pair.store.fence_session_for_test(B).await.unwrap();
    pair.apply(false).await;
    pair.visible(A);
    assert_eq!(pair.hub.editing_id(A),Some(pair.row.id.clone()));
    pair.restart(A).await;
}

#[tokio::test]
async fn scheduled_body_has_one_home_after_stop() {
    let mut pair = Pair::new().await;
    pair.row.schedule = Some(serde_json::from_value(json!({"fire_at_ms":4_000_000_000_000_i64})).unwrap());
    pair.hub.inner.sessions.lock().get_mut(A).unwrap().drafts[0] = pair.row.clone();
    pair.store.update_pending(A,&[],std::slice::from_ref(&pair.row)).await.unwrap();
    pair.move_one();
    pair.apply(true).await;
    pair.restart(B).await;
}

#[tokio::test]
async fn repeat_same_move_has_one_commit() {
    let mut pair = Pair::new().await;
    pair.move_one();
    pair.move_one();
    pair.apply(true).await;
    pair.restart(B).await;
}
