//! A notice becomes a draft while the Store refuses writes, or while its return to the
//! queue is still being stored.
use super::superseded_tests::{World, worker, written_in};
use super::*;
use crate::core::{Hub, PersistenceHealth, StoreSink, StoreWrite};
use std::sync::Mutex;
use std::time::Duration;

/// What the Store has, and how many of its next acknowledged writes it refuses.
#[derive(Default)]
struct Stored {
    refuse: usize,
    refused: usize,
    queue: usize,
    drafts: Vec<String>,
    settled: Vec<(String, String)>,
    retired: usize,
}

async fn replaced(refuse: usize) -> (World, Arc<Mutex<Stored>>) {
    let (sink, mut writes) = StoreSink::channel(64, Arc::new(PersistenceHealth::default()));
    let hub = Hub::with_store(Some(sink));
    let acks = hub.store_ack_sink();
    let stored = Arc::new(Mutex::new(Stored::default()));
    let store = Arc::clone(&stored);
    tokio::spawn(async move {
        while let Some(write) = writes.recv().await {
            let mut stored = store.lock().unwrap();
            match write {
                StoreWrite::UpdatePending {
                    ack_id,
                    queue,
                    drafts,
                    settled_notices,
                    ..
                } => {
                    if stored.refuse > 0 && ack_id.is_some() {
                        stored.refuse -= 1;
                        stored.refused += 1;
                        acks.complete(ack_id.unwrap(), Err("full".into()));
                        continue;
                    }
                    stored.queue = queue.len();
                    stored.drafts = drafts.into_iter().map(|draft| draft.text).collect();
                    stored.settled.extend(settled_notices);
                    if let Some(id) = ack_id {
                        acks.complete(id, Ok(true));
                    }
                }
                StoreWrite::MutateInFlightPrompts { .. } => stored.retired += 1,
                _ => {}
            }
        }
    });
    let world = written_in(hub, "claude-code");
    world.report(worker("claude-code", "epoch-2")).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    {
        let mut stored = stored.lock().unwrap();
        stored.refuse = refuse;
        stored.retired = 0;
    }
    (world, stored)
}

fn shown(world: &World) -> (usize, usize) {
    let (queue, drafts) = world.hub.queue_and_drafts("s", |_| true).unwrap();
    (queue.len(), drafts.len())
}

/// Nobody sees a draft that is not stored, and the record of the notice stays until then.
#[tokio::test(start_paused = true)]
async fn delivery_a1_x5_a_refused_draft_is_stored_later_with_the_end_of_its_notice() {
    for refuse in [1, 3, 9] {
        let (world, stored) = replaced(refuse).await;
        world.answer(false, Some("unhanded: gone")).await;
        assert_eq!(shown(&world), (0, 0), "{refuse}");
        {
            let stored = stored.lock().unwrap();
            assert!(stored.refused > 0, "{refuse}");
            assert_eq!((stored.drafts.len(), stored.retired), (0, 0), "{refuse}");
        }
        tokio::time::sleep(Duration::from_secs(300)).await;
        assert_eq!(shown(&world), (0, 1), "{refuse}");
        let stored = stored.lock().unwrap();
        assert_eq!(stored.refused, refuse);
        assert_eq!(
            (stored.queue, &*stored.drafts),
            (0, &["done".to_owned()][..])
        );
        let notice = super::superseded_tests::NOTICE.to_owned();
        let end = "execution_recovery_parked".to_owned();
        assert_eq!(stored.settled, [(notice, end)], "{refuse}");
        assert_eq!(stored.retired, 1, "{refuse}");
    }
}

/// The wait for the Machine ends while the return is being stored.
#[tokio::test(start_paused = true)]
async fn delivery_a1_x4_a_return_that_is_being_stored_decides_first() {
    for returned in [true, false] {
        for disconnected in [false, true] {
            let case = format!("returned {returned}, disconnected {disconnected}");
            let (world, stored) = replaced(0).await;
            let hub = &world.hub;
            let lock = hub.pending_commit_lock("s").await;
            let UndeliveredRequeue::Pending(mut preview, ack) =
                hub.preview_and_send_undelivered_notice_requeue(world.returned())
            else {
                panic!("not stored");
            };
            assert!(ack.await.unwrap().unwrap(), "{case}");
            if disconnected {
                world.runtime.disconnect();
            }
            tokio::time::sleep(Duration::from_secs(31)).await;
            assert_eq!(shown(&world), (0, 0), "{case}");
            if returned {
                hub.commit_undelivered_notice_requeue(&mut preview);
            } else {
                hub.abort_undelivered_notice_requeue(&mut preview, false);
            }
            drop(lock);
            tokio::time::sleep(Duration::from_secs(1)).await;
            let kept = if returned { (1, 0) } else { (0, 1) };
            assert_eq!(shown(&world), kept, "{case}");
            let stored = stored.lock().unwrap();
            assert_eq!((stored.queue, stored.drafts.len()), kept, "{case}");
        }
    }
}
