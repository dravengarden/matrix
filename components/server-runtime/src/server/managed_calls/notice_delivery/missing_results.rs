//! The calls whose result may not have reached the agent of their session.
//!
//! Such a notice was handed over, and nothing shows that it arrived. It is never sent
//! again, so only a person can let the session go on. Their next prompt ends this.
use crate::store::{CallNoticeDelivery, NoticeDeliveryState, Store};
use std::collections::{HashMap, HashSet};

/// The second is what the first becomes once its worker is gone for good.
const UNCONFIRMED: [&str; 2] = ["dispatch_unconfirmed", "dispatch_irrecoverable"];

pub(in crate::server::managed_calls) async fn of(
    store: &Store,
    parent: &str,
    deliveries: &HashMap<String, CallNoticeDelivery>,
) -> HashSet<String> {
    let mut missing = HashSet::new();
    for (call, notice) in deliveries {
        let reason = notice.reason.as_deref().unwrap_or_default();
        if notice.state != NoticeDeliveryState::Unknown || !UNCONFIRMED.contains(&reason) {
            continue;
        }
        let handed_over = notice
            .dispatch_started_at_ms
            .unwrap_or(notice.created_at_ms);
        match store.person_wrote_after(parent, handed_over).await {
            Ok(false) => {
                missing.insert(call.clone());
            }
            Ok(true) => {}
            Err(error) => tracing::warn!(%error, "nobody knows whether a person wrote since"),
        }
    }
    missing
}

#[cfg(test)]
mod tests {
    use super::super::tests::{admit_and_complete_call, insert_parent, setup_store};
    use super::*;
    use crate::prompt_origin::{DeliveryOrigin, PromptDispatchRecord};

    #[tokio::test]
    async fn an_unconfirmed_result_is_missing_until_a_person_writes() {
        let (store, root) = setup_store("missing-results").await;
        insert_parent(&store, "p", "exited").await;
        for call in ["sent", "waits", "dead"] {
            admit_and_complete_call(&store, "p", call, 1_000).await;
        }
        let calls = ["sent", "waits", "dead"].map(String::from);
        let missing = async || {
            let deliveries = store.call_notice_deliveries_for_parent("p", &calls);
            let missing = of(&store, "p", &deliveries.await.unwrap()).await;
            let mut missing: Vec<_> = missing.into_iter().collect();
            missing.sort();
            missing
        };
        assert!(missing().await.is_empty(), "they only wait");
        for (call, reason) in [
            ("sent", "dispatch_unconfirmed"),
            ("dead", "dispatch_irrecoverable"),
        ] {
            let id = format!("call-notice:{call}");
            store
                .begin_call_notice_dispatch("p", &id, "command", 2_000)
                .await
                .unwrap();
            assert!(missing().await.iter().all(|other| other != call));
            store
                .mark_call_notice_unknown("p", &id, reason, None, 2_500)
                .await
                .unwrap();
        }
        assert_eq!(missing().await, ["dead", "sent"]);

        let wrote = async |cmid: &str, origin: DeliveryOrigin| {
            let record = PromptDispatchRecord {
                session_id: "p".into(),
                cmid: cmid.into(),
                trigger: origin.clone(),
                origin,
                dispatched_at_ms: 3_000,
                undelivered_retired: false,
                dispatch_seq: 0,
            };
            store.record_prompt_dispatch(&record).await.unwrap();
        };
        wrote("another-notice", DeliveryOrigin::peer("another")).await;
        assert_eq!(missing().await, ["dead", "sent"]);
        wrote("message", DeliveryOrigin::Owner).await;
        assert!(missing().await.is_empty());
        drop(store);
        let _ = std::fs::remove_dir_all(root);
    }
}
