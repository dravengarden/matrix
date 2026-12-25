//! A queue that a message holds which ended the turn before it.
use super::*;

const OPERATION: &str = "op-1";

impl Desk {
    async fn receipt(&self, result: Option<&Value>) {
        let operation = format!("send:{OPERATION}");
        let admitted = (self.store)
            .admit_agent_operation("system", S, &operation, "hash")
            .await;
        admitted.unwrap();
        if let Some(result) = result {
            (self.store)
                .finish_agent_operation("system", S, &operation, result)
                .await
                .unwrap();
        }
    }
}

fn held() -> Seed {
    let mut seed = full();
    let hold = (keys::SESSION_DELIVERY_HOLD_PREFIX, json!(OPERATION));
    seed.settings.push(hold);
    seed
}

#[tokio::test]
async fn a_hold_whose_message_is_over_goes_both_ways() {
    let mut desk = Desk::new(held()).await;
    desk.receipt(Some(&json!({"status": "unknown"}))).await;
    let before = desk.main().await;
    for _ in 0..2 {
        assert_eq!(desk.hub.delivery_hold(S).as_deref(), Some(OPERATION));
        desk.moves().to_actor(S).await.unwrap();
        assert_eq!(desk.state().delivery_hold.as_deref(), Some(OPERATION));
        assert_eq!(desk.hub.delivery_hold(S).as_deref(), Some(OPERATION));
        desk.moves().to_hub(S).await.unwrap();
        assert_eq!(desk.main().await, before);
    }
    // Nothing leaves past it.
    desk.moves().to_actor(S).await.unwrap();
    desk.give(Rule::Pause { on: false }, None).await.unwrap();
    desk.nothing_left();

    // A person releases it in the actor, and the Hub gets none back.
    desk.give(Rule::Pause { on: true }, None).await.unwrap();
    let operation = OPERATION.to_owned();
    desk.give(
        Rule::ReleaseDelivery {
            operation,
            by_person: true,
        },
        None,
    )
    .await
    .unwrap();
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(desk.hub.delivery_hold(S), None);
    let stored = desk.main().await;
    assert!(stored.settings[keys::SESSION_DELIVERY_HOLD_PREFIX].is_null());
    desk.nothing_left();
    desk.end().await;
}

/// Its message still leaves, or its hold ends at once.
#[tokio::test]
async fn a_hold_whose_message_is_on_its_way_stays() {
    for receipt in [None, Some(json!({"status": "submitted"}))] {
        let mut desk = Desk::new(held()).await;
        let before = desk.main().await;
        desk.receipt(receipt.as_ref()).await;
        let error = desk.moves().to_actor(S).await.unwrap_err();
        assert_eq!(reasons(&error), ["delivery_hold"]);
        assert!(!desk.hub.is_actor_session(S));
        assert_eq!(desk.main().await, before);
        desk.nothing_left();
        desk.end().await;

        let mut desk = Desk::new(full()).await;
        desk.moves().to_actor(S).await.unwrap();
        let operation = OPERATION.to_owned();
        desk.give(Rule::HoldDelivery { operation }, None)
            .await
            .unwrap();
        desk.receipt(receipt.as_ref()).await;
        let error = desk.moves().to_hub(S).await.unwrap_err();
        assert_eq!(reasons(&error), ["delivery_hold"]);
        assert_eq!(desk.owned(), Some(1));
        desk.nothing_left();
        desk.end().await;
    }
}
