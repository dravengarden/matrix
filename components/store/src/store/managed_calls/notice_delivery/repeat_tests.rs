//! An event that is read twice settles no notice a second time.

use std::collections::HashMap;

use rand::{Rng as _, SeedableRng as _, rngs::StdRng};
use serde_json::json;

use super::CallNoticeDelivery;
use super::tests::{complete_steps, make_notify_call};
use crate::store::Store;
use crate::store::fixtures::random_notice_echoes;

const CALLS: usize = 3;

async fn notices(store: &Store, session: &str) -> Vec<CallNoticeDelivery> {
    let mut all = Vec::new();
    for call in 0..CALLS {
        let id = format!("{session}-{call}");
        all.push(
            store
                .call_notice_delivery(session, &id)
                .await
                .unwrap()
                .unwrap(),
        );
    }
    all
}

async fn every_event_again(url: &str) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let mut settled = HashMap::<String, usize>::new();
    for seed in 0..40 {
        let session = format!("repeat-{seed}");
        let meta = json!({"id": session, "provider": "codex", "machine_id": "hawk",
            "cwd": "/workspace", "title": "Parent", "origin": "api", "status": "running"});
        let meta = serde_json::from_value(meta).unwrap();
        store.insert_session(&meta).await.unwrap();
        let mut cmids = Vec::new();
        for call in 0..CALLS {
            let id = format!("{session}-{call}");
            let (record, request) = make_notify_call(&session, &id, &id, true);
            store.admit_managed_call(&record, &request).await.unwrap();
            let steps = complete_steps(&record, 200);
            assert!(
                store
                    .advance_managed_call_through(&record, &steps)
                    .await
                    .unwrap()
            );
            cmids.push(format!("call-notice:{id}"));
        }
        let mut rng = StdRng::seed_from_u64(seed);
        let events = random_notice_echoes(&mut rng, &session, &cmids);
        let none = HashMap::new();
        for last in 0..events.len() {
            let event = std::slice::from_ref(&events[last]);
            store.upsert_event_batch(event, &none).await.unwrap();
            let once = notices(&store, &session).await;
            // The event again, and all of them again from an older position.
            for from in [last, rng.gen_range(0..=last)] {
                store
                    .upsert_event_batch(&events[from..=last], &none)
                    .await
                    .unwrap();
                let again = notices(&store, &session).await;
                assert_eq!(again, once, "seed {seed}, events {from} to {last}");
            }
        }
        for notice in notices(&store, &session).await {
            *settled
                .entry(format!("{:?} {:?}", notice.state, notice.reason))
                .or_default() += 1;
        }
    }
    // The transcripts reach every way a notice settles.
    for reason in [
        "turn_completed",
        "turn_not_completed",
        "worker_stopped",
        "superseded_by_user_turn",
    ] {
        assert!(
            settled.keys().any(|state| state.contains(reason)),
            "{reason}: {settled:?}"
        );
    }
}

#[tokio::test]
async fn an_event_read_twice_changes_no_notice() {
    every_event_again("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_an_event_read_twice_changes_no_notice() {
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated database URL");
    every_event_again(&url).await;
}
