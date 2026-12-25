//! Prompts of one Claude account that never left a lost connection, after the Controller
//! started again. Half of the sessions are the Hub's and half have an actor. For the Hub
//! this is the first send of what a person asked for, and it is the same for an actor: in
//! the common turn of the account, and never while the account is on hold.
use std::time::Instant;

use super::*;

const HUBS: [&str; 2] = ["hub-0", "hub-1"];
const ACTORS: [&str; 2] = ["actor-0", "actor-1"];
/// Longer than the 15 seconds between two starts of one account, shorter than two of them.
const TURN: Duration = Duration::from_secs(25);

/// Every session asked for a worker that never came, and the connection was lost. The
/// process knows that no prompt left, has stored it, and is killed.
async fn never_left(directory: &Path, machine: &Machine, held: bool) {
    let hub = HubController::start(directory, machine).await;
    hub.start_without_gap();
    let host = home(directory).await;
    machine.lose_launches(true);
    let prompts = Arc::new(handler(&hub, &host));
    let mut asking = tokio::task::JoinSet::new();
    for session in ACTORS {
        hub.add_session(session).await;
        begin(&host, session).await;
        let request = decided(&host, session, session).await;
        let prompts = Arc::clone(&prompts);
        asking.spawn(async move { ask(&prompts, request).await });
    }
    for session in HUBS {
        hub.add_session(session).await;
        hub.submit(session, session, session).await;
    }
    let all = HUBS.len() + ACTORS.len();
    let asked = tokio::time::timeout(Duration::from_secs(60), async {
        while machine.asked_to_start().len() < all {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    asked.await.expect("every session asks for a worker");
    hub.disconnect();
    while let Some(reply) = asking.join_next().await {
        let reply = reply.unwrap();
        assert_eq!(reply.outcome, EffectOutcome::NotApplied, "{reply:?}");
        assert_eq!(reply.result[PASSES], json!(true));
    }
    for session in ACTORS {
        let back = Rule::Returned {
            epoch: state(&host, session).sent.unwrap().epoch,
            keeps_request: true,
            passes: true,
            reason: None,
        };
        give(&host, session, "back", &decide(back, None)).await;
    }
    for session in HUBS {
        let back = tokio::time::timeout(Duration::from_secs(60), async {
            // The wait comes after the row, and without it nothing sends the prompt again.
            let waits = || {
                (hub.hub().session_info(session))
                    .is_some_and(|info| info.meta.resource_wait.is_some())
            };
            while hub.seen(session, session).0 != 1 || !waits() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        back.await.expect("it waits in the Hub again");
    }
    if held {
        hold_account(hub.state(), HUBS[0]).await;
    }
    let stored = hub.hub().store_barrier().unwrap().await;
    assert!(stored.unwrap().unwrap());
    drop(prompts);
    drop(host);
    hub.end(End::Crash).await;
    assert!(machine.settled().await.is_empty(), "nothing left");
    machine.lose_launches(false);
}

/// The actor offers its prompt until it leaves.
async fn leaves(prompts: Arc<Prompts>, host: Arc<Host>, session: &str) {
    let mut request = leaving(&host, session, Origin::Owner);
    for _ in 0..600 {
        let reply = ask(&prompts, request).await;
        if reply.outcome == EffectOutcome::Applied {
            return;
        }
        assert_eq!(reply.outcome, EffectOutcome::NotApplied, "{reply:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
        request = again(&host, session, Origin::Owner).await;
    }
    panic!("{session} never left");
}

/// What is recorded of every session, and when each asked for its worker.
fn recorded(hub: &HubController, machine: &Machine, before: usize, begun: Instant) -> String {
    let sessions = HUBS.iter().chain(&ACTORS).map(|session| {
        let meta = hub.hub().session_info(session).unwrap().meta;
        let queued = (hub.hub().queue_and_drafts(session, |_| true)).map(|(queue, _)| queue.len());
        format!(
            "{session}: {:?} queued {queued:?} waits {:?}",
            meta.status, meta.resource_wait
        )
    });
    let sessions = sessions.collect::<Vec<_>>().join("; ");
    let asked = machine.asked_to_start().split_off(before);
    let asked: Vec<_> = (asked.iter())
        .map(|(session, at)| format!("{session} at {:.1} s", (*at - begun).as_secs_f32()))
        .collect();
    format!(
        "{:.1} s: {sessions}; asked: {asked:?}",
        begun.elapsed().as_secs_f32()
    )
}

async fn all_leave_in_turn(held: bool) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    never_left(directory.path(), &machine, held).await;
    let before = machine.asked_to_start().len();
    let begun = Instant::now();
    let hub = HubController::start(directory.path(), &machine).await;
    eprintln!(
        "RECORDED held={held} start {}",
        recorded(&hub, &machine, before, begun)
    );
    let host = home(directory.path()).await;
    let prompts = Arc::new(handler(&hub, &host));
    for session in ACTORS {
        give(&host, session, "drain", &drain()).await;
    }
    if held {
        for session in ACTORS {
            let request = leaving(&host, session, Origin::Owner);
            let reply = ask(&prompts, request).await;
            assert_eq!(reply.outcome, EffectOutcome::NotApplied);
            assert_eq!(reply.result[ACCOUNT_REFUSED], json!(true));
            again(&host, session, Origin::Owner).await;
        }
        // Longer than the time between two starts.
        tokio::time::sleep(Duration::from_secs(20)).await;
        assert_eq!(machine.asked_to_start().len(), before, "started while held");
        assert!(machine.settled().await.is_empty(), "sent while held");
        hub.release_account().await;
    }
    let mut asking = tokio::task::JoinSet::new();
    for session in ACTORS {
        asking.spawn(leaves(Arc::clone(&prompts), Arc::clone(&host), session));
    }
    let all = HUBS.len() + ACTORS.len();
    // Each start may only wait for its turn after the one before, not longer.
    for count in 1..=all {
        let turn = tokio::time::timeout(TURN, async {
            while machine.asked_to_start().len() < before + count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        let came = turn.await.is_ok();
        let recorded = recorded(&hub, &machine, before, begun);
        eprintln!("RECORDED held={held} {recorded}");
        assert!(came, "start {count} did not come in its turn: {recorded}");
    }
    assert!(machine.wait_for(all).await, "{}", hub.explain().await);
    while let Some(left) = asking.join_next().await {
        left.unwrap();
    }
    let asked = machine.asked_to_start().split_off(before);
    assert_eq!(asked.len(), all, "{asked:?}");
    for two in asked.windows(2) {
        let gap = two[1].1 - two[0].1;
        assert!(gap >= Duration::from_secs(14), "one burst: {asked:?}");
    }
    let mut sent: Vec<_> = (machine.settled().await.into_iter())
        .map(|sent| sent.id)
        .collect();
    sent.sort_unstable();
    assert_eq!(sent, [ACTORS, HUBS].concat(), "each once");
    drop(prompts);
    hub.end(End::Release).await;
}

#[tokio::test]
async fn prompts_that_never_left_start_in_turn_after_a_restart() {
    all_leave_in_turn(false).await;
}

#[tokio::test]
async fn prompts_that_never_left_wait_for_the_hold_after_a_restart() {
    all_leave_in_turn(true).await;
}
