//! Who waits for whom in the queue of a protected account.
use super::*;
use crate::core::{ActorView, SessionOrigin};

fn hub(count: usize) -> (Hub, Vec<String>) {
    let hub = Hub::new();
    let ids: Vec<_> = (0..count).map(|n| format!("s{n}")).collect();
    ids.iter().for_each(|id| add(&hub, id, "claude-code"));
    (hub, ids)
}

fn add(hub: &Hub, id: &str, provider: &str) {
    let (id, provider) = (id.to_owned(), provider.to_owned());
    let origin = SessionOrigin::Web;
    hub.create_local_session(id.clone(), provider, "/tmp".into(), id, origin, false);
}

fn runs(hub: &Hub, id: &str, runs: bool) {
    let status = if runs { Status::Busy } else { Status::Running };
    hub.set_status(id, status, None);
}

fn of_actor(hub: &Hub, id: &str) {
    hub.show_actor(id, Some(ActorView::default()));
}

#[tokio::test]
async fn prompts_of_the_hub_leave_side_by_side_without_an_actor() {
    let (hub, ids) = hub(20);
    let mut leaving = Vec::new();
    for id in &ids {
        leaving.push(hub.leave_from_hub(id, "m").expect("it waits for nobody"));
        runs(&hub, id, true);
    }
}

#[tokio::test]
async fn prompts_of_both_leave_one_at_a_time_in_order() {
    let (hub, _) = hub(6);
    add(&hub, "pi", "matrix-pi-anthropic");
    add(&hub, "codex", "codex");
    let first = hub.leave_from_hub("s0", "m").unwrap();
    // They ask again and again, whoever comes first.
    let order = ["s1", "s2", "s3", "s4"];
    let ask = |id: &str| match id {
        "s1" | "s4" => hub.leave_from_actor(id, "m"),
        _ => hub.leave_from_hub(id, "m"),
    };
    for id in order {
        assert!(ask(id).is_none(), "{id} beside a prompt of the Hub");
    }
    for other in ["pi", "codex"] {
        assert!(hub.leave_from_actor(other, "m").is_some(), "{other}");
    }
    drop(first);
    for (n, id) in order.into_iter().enumerate() {
        for later in order[n + 1..].iter().rev() {
            assert!(ask(later).is_none(), "{later} before {id}");
        }
        let leaves = ask(id).expect("it is the first");
        for later in &order[n + 1..] {
            assert!(ask(later).is_none(), "{later} beside {id}");
        }
        drop(leaves);
    }
    assert!(hub.leave_from_hub("s5", "m").is_some());
}

/// Whoever has the turns that run.
#[tokio::test]
async fn with_actors_no_more_turns_run_than_before() {
    for of_actors in [0, 1, 5, TURNS_SIDE_BY_SIDE] {
        let (hub, ids) = hub(TURNS_SIDE_BY_SIDE + 3);
        for (n, id) in ids.iter().take(TURNS_SIDE_BY_SIDE).enumerate() {
            runs(&hub, id, true);
            if n < of_actors {
                of_actor(&hub, id);
            }
        }
        let [actor, next, last] = &ids[TURNS_SIDE_BY_SIDE..] else {
            unreachable!()
        };
        // Accounts that only have turns of the Hub have no peak.
        assert_eq!(
            hub.prompt_may_leave(next, "m"),
            of_actors == 0,
            "{of_actors}"
        );
        assert!(!hub.actor_may_leave(actor, "m"), "{of_actors}");
        assert!(
            hub.leave_from_hub(last, "m").is_none(),
            "{of_actors}: a full account"
        );
        runs(&hub, &ids[0], false);
        let first = if of_actors == 0 { actor } else { next };
        let [mut left, mut waits] = [Vec::new(), Vec::new()];
        for id in [last, next, actor] {
            let leaves = if id == actor {
                hub.leave_from_actor(id, "m")
            } else {
                hub.leave_from_hub(id, "m")
            };
            match leaves {
                Some(leaves) => {
                    runs(&hub, id, true);
                    drop(leaves);
                    left.push(id);
                }
                None => waits.push(id),
            }
        }
        assert_eq!((left, waits.len()), (vec![first], 2), "{of_actors}");
    }
}

/// Two prompts of the Hub that were given to the dispatcher together do not count each
/// other for ever.
#[tokio::test]
async fn a_prompt_that_waits_is_no_turn() {
    let (hub, ids) = hub(TURNS_SIDE_BY_SIDE + 1);
    of_actor(&hub, &ids[0]);
    let running = ids.iter().take(TURNS_SIDE_BY_SIDE - 1);
    running.for_each(|id| runs(&hub, id, true));
    let both = &ids[TURNS_SIDE_BY_SIDE - 1..];
    let on_its_way = |id: &str, on: bool| {
        let mut sessions = hub.inner.sessions.lock();
        sessions.get_mut(id).unwrap().in_flight = on;
    };
    both.iter().for_each(|id| on_its_way(id, true));
    assert!(
        hub.leave_from_hub(&both[0], "m").is_none(),
        "beside the other one"
    );
    assert!(hub.leave_from_hub(&both[1], "m").is_none(), "it came later");
    assert!(hub.leave_from_hub(&both[0], "m").is_some());
}

/// A prompt that was held, paused or deleted does not ask again.
#[tokio::test(start_paused = true)]
async fn a_place_is_kept_only_while_somebody_asks() {
    let (hub, _) = hub(3);
    let first = hub.leave_from_hub("s0", "m").unwrap();
    assert!(!hub.actor_may_leave("s1", "m"));
    assert!(hub.leave_from_hub("s2", "m").is_none());
    drop(first);
    tokio::time::advance(KEPT / 2).await;
    assert!(!hub.prompt_may_leave("s2", "m"), "s1 has its place");
    tokio::time::advance(KEPT / 2).await;
    assert!(hub.prompt_may_leave("s2", "m"));
}

/// Another prompt of the session does not take the place of the one before it.
#[tokio::test]
async fn a_place_belongs_to_one_prompt() {
    let (hub, _) = hub(3);
    let first = hub.leave_from_actor("s0", "a").unwrap();
    assert!(hub.leave_from_hub("s1", "old").is_none());
    assert!(hub.leave_from_hub("s2", "m").is_none());
    assert!(hub.leave_from_hub("s1", "new").is_none());
    drop(first);
    // The line still goes on, although no actor is in it.
    of_actor(&hub, "s0");
    runs(&hub, "s0", true);
    assert!(hub.leave_from_hub("s1", "new").is_none(), "s2 came first");
    assert!(hub.leave_from_hub("s2", "m").is_some());
    assert!(hub.leave_from_hub("s1", "new").is_some());
}
