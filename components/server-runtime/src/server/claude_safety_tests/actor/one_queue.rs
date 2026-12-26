//! The queue of one account, through the lane itself. No prompt of Claude leaves
//! through the lane, so the account is one of a Provider without a row in the table
//! of protected accounts, which gets the same protection.
use super::*;
use crate::{
    account_protection::TURNS_SIDE_BY_SIDE,
    core::SessionMark,
    server::capability_exposure::test_support::OWNER_ID,
    store::agent_api_operations::Admission,
    superagent::{DispatchContext, PROMPT_PREFIX},
};

const UNKNOWN: &str = "invented";

/// Turns of the Hub fill the account. Prompts of actors and of the Hub then leave one by
/// one as turns end, and never more turns run than before.
#[tokio::test]
async fn prompts_of_actors_wait_for_room_and_keep_their_order() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = Actors::start_shown(directory.path(), &machine).await;
    actors.hub.pace_starts(Duration::from_millis(100));
    let of_hub: Vec<_> = (0..TURNS_SIDE_BY_SIDE)
        .map(|n| format!("hub-{n}"))
        .collect();
    for id in &of_hub {
        actors.hub.add_session_of(UNKNOWN, id).await;
        actors.hub.submit(id, id, "x").await;
    }
    let full = TURNS_SIDE_BY_SIDE;
    assert!(
        machine.wait_for(full).await,
        "{}",
        actors.hub.explain().await
    );
    let ours = ["a", "b", "c"];
    for id in ours {
        actors.hub.add_session_of(UNKNOWN, id).await;
        actors.hub.hub().mark_session(id, SessionMark::Moved);
        begin(&actors.host, id).await;
        // Its worker runs already.
        machine.run_idle(id, Vec::new());
    }
    let known = actors.hub.hub().actor_sessions();
    assert!(ours.iter().all(|id| known.iter().any(|known| known == id)));
    for id in ours {
        give(&actors.host, id, "client", &submit(id)).await;
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    actors.hub.add_session_of(UNKNOWN, "late").await;
    actors.hub.submit("late", "late", "x").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(machine.delivered().len(), full, "beside a full account");
    for (n, id) in ["a", "b", "c", "late"].into_iter().enumerate() {
        machine.finish(&of_hub[n]);
        assert!(
            machine.wait_for(full + n + 1).await,
            "{}",
            actors.hub.explain().await
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
        let sent = machine.delivered();
        assert_eq!(sent.len(), full + n + 1, "one for each that ended");
        assert_eq!(sent[full + n].id, id);
        assert_eq!(machine.running(), full);
    }
    actors.end(End::Release).await;
}

/// An actor from before its account was protected has the looser rule in its state.
#[tokio::test]
async fn an_older_actor_gets_the_rule_of_the_table() {
    let directory = tempfile::tempdir().unwrap();
    let hub = HubController::start(directory.path(), &Machine::default()).await;
    let providers = [("claude-code", true), (UNKNOWN, true), ("codex", false)];
    for (provider, _) in providers {
        hub.add_session_of(provider, provider).await;
    }
    let old = home(directory.path()).await;
    for (id, _) in providers {
        begin(&old, id).await;
        assert!(!state(&old, id).identity.counts_restarts, "{id}");
    }
    drop(old);
    let host = home_of(directory.path(), Some(hub.hub())).await;
    for (id, counts) in providers {
        give(&host, id, "pause", &decide(Rule::Pause { on: true }, None)).await;
        assert_eq!(state(&host, id).identity.counts_restarts, counts, "{id}");
    }
    hub.end(End::Release).await;
}

/// A prompt of the superagent from the Hub has no queue to go back to. While an actor's
/// prompt leaves, it waits as the one that its session sends, without a place of the
/// dispatcher. It reaches its own last check once, or never if the owner wrote meanwhile.
#[tokio::test]
async fn a_supervised_prompt_waits_for_an_actor_and_goes_once() {
    for owner_writes in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let machine = Machine::default();
        let controller = HubController::start(directory.path(), &machine).await;
        let hub = controller.hub();
        for id in ["boss", "s", "actor"] {
            controller.add_session_of(UNKNOWN, id).await;
            hub.set_status(id, crate::core::Status::Running, None);
        }
        let places = hub.dispatch_places().available_permits();
        let leaves = hub.leave_from_actor("actor", "effect").unwrap();
        let context = DispatchContext {
            owner: OWNER_ID.into(),
            coordinator: "boss".into(),
            worker: "s".into(),
            revision: 1,
            evidence: "e".into(),
            follow_up: true,
        };
        let target = context.target().to_owned();
        let cmid = format!("{PROMPT_PREFIX}one");
        assert!(hub.dispatch_superagent_once(&target, "look".into(), cmid.clone(), context));
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(hub.session_has_in_flight_prompt(&target), "it was dropped");
        assert_eq!(hub.dispatch_places().available_permits(), places);
        if owner_writes {
            controller.submit(&target, "typed", "x").await;
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        drop(leaves);
        tokio::time::sleep(Duration::from_secs(4)).await;
        // The superagent is not set up here, so its own check refuses. It says that it
        // was asked: the operation is known.
        let digest = crate::superagent::patterns::digest(cmid.as_bytes());
        let store = controller.store();
        let operation = format!("sa-delivery-{digest}");
        let again = store.admit_agent_operation(OWNER_ID, "s", &operation, "e");
        let unasked = matches!(again.await.unwrap(), Admission::New);
        assert_eq!(unasked, owner_writes);
        let sent = machine.delivered();
        assert!(
            sent.iter().all(|sent| sent.session == target),
            "{owner_writes}"
        );
        assert_eq!(sent.len(), usize::from(owner_writes));
        controller.end(End::Release).await;
    }
}
