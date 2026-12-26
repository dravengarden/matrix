//! The hold of a message whose end nobody knows, alike in the Hub and with an actor.
use super::prompts::{say, signed_in, turn_of};
use super::*;
use crate::core::settings_keys::SESSION_DELIVERY_HOLD_PREFIX;
use crate::server::claude_safety_tests::released_hold::{
    OPERATION, idle, left_behind, nobody_else_releases, release,
};
use axum::http::StatusCode;

#[test]
fn only_a_person_releases_a_hold_alike_in_the_hub_and_with_an_actor() {
    in_pairs([false, true], |home| {
        let case = format!("actor={home}");
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        signed_in(dir, &machine, false);
        let held = (MOVED, OPERATION);
        process(async {
            let controller = runs(dir, &machine).await;
            if home {
                shifts(&controller, dir, "home").await;
            }
            say(&controller, "go").await;
            turn_of(&controller, &machine, "go", 1).await;
            left_behind(&controller, MOVED, None).await;
            if home {
                let operation = OPERATION.to_owned();
                give(&controller, Rule::HoldDelivery { operation }).await;
            } else {
                let key = format!("{SESSION_DELIVERY_HOLD_PREFIX}{MOVED}");
                let (store, value) = (controller.store(), json!(OPERATION));
                store.put_setting(&key, &value).await.unwrap();
                (controller.hub()).publish_delivery_hold(MOVED, Some(OPERATION.into()));
            }
            say(&controller, "next").await;
            idle(&controller, MOVED).await;
            nobody_else_releases(&controller, &machine, held, &case).await;
            let stored = controller.hub().store_barrier().unwrap().await;
            assert!(stored.unwrap().unwrap());
            controller.end(End::Crash).await;
        });
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            assert_eq!(controller.hub().is_actor_session(MOVED), home);
            idle(&controller, MOVED).await;
            let restarted = format!("{case}, restarted");
            nobody_else_releases(&controller, &machine, held, &restarted).await;
            nothing_leaves(&machine, 1).await;
            let person = RequestCaller::Person;
            let (status, says) = release(&controller, MOVED, OPERATION, person).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{case}: {says}");
            turn_of(&controller, &machine, "next", 2).await;
            assert_eq!(controller.hub().delivery_hold(MOVED), None);
            controller.end(End::Release).await;
        });
        gone(dir);
    });
}
