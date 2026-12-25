//! Prompts of one Claude account that never left a lost connection, after the Controller
//! started again. Half of the sessions are the Hub's and half have an actor. For the Hub
//! this is the first send of what a person asked for, and it is the same for an actor: in
//! the common turn of the account, and never while the account is on hold or the
//! Controller crashes again and again.
use std::time::Instant;

use tokio::task::JoinSet;

use super::*;
use crate::{
    core::wait_reason::CRASH_LOOP,
    prompt_origin::RequestCaller,
    server::claude_safety_tests::crash_loop::{LONG, looping, shows_the_loop, signed_in},
    server::session_api::new_session_id,
};

const HUBS: [&str; 2] = ["hub-0", "hub-1"];
const ACTORS: [&str; 2] = ["actor-0", "actor-1"];
/// Longer than the 15 seconds between two starts of one account, shorter than two of them.
const TURN: Duration = Duration::from_secs(25);
/// A loop is over when a process has run for so long. Without the brake two of the
/// sessions would have started by then.
const RUN: Duration = Duration::from_secs(40);

/// Every session asked for a worker that never came, and the connection was lost. The
/// process knows that no prompt left, has stored it, and is killed.
async fn never_left(directory: &Path, machine: &Machine, held: bool) {
    let hub = HubController::start(directory, machine).await;
    hub.start_without_gap();
    let host = home(directory).await;
    machine.lose_launches(true);
    let prompts = Arc::new(handler(&hub, &host));
    let mut asking = JoinSet::new();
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
    // Longer than a loop and the turns of all sessions after it.
    for _ in 0..900 {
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
    let asking = offer(&prompts, &host);
    each_in_turn(&hub, &machine, (before, begun), asking).await;
    drop(prompts);
    hub.end(End::Release).await;
}

fn offer(prompts: &Arc<Prompts>, host: &Arc<Host>) -> JoinSet<()> {
    let ask = |session| leaves(Arc::clone(prompts), Arc::clone(host), session);
    ACTORS.into_iter().map(ask).collect()
}

/// Every session starts in its turn and sends its prompt once. `before`: how many
/// asked for a worker before this process, which began at `begun`.
async fn each_in_turn(
    hub: &HubController,
    machine: &Machine,
    (before, begun): (usize, Instant),
    mut asking: JoinSet<()>,
) {
    let all = HUBS.len() + ACTORS.len();
    // Each start may only wait for its turn after the one before, not longer.
    for count in 1..=all {
        let turn = tokio::time::timeout(TURN, async {
            while machine.asked_to_start().len() < before + count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        let came = turn.await.is_ok();
        let recorded = recorded(hub, machine, before, begun);
        eprintln!("RECORDED {recorded}");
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
}

#[tokio::test]
async fn prompts_that_never_left_start_in_turn_after_a_restart() {
    all_leave_in_turn(false).await;
}

#[tokio::test]
async fn prompts_that_never_left_wait_for_the_hold_after_a_restart() {
    all_leave_in_turn(true).await;
}

/// The process that knew it is killed, and so are the next two. Until the one after
/// them has run long enough nothing starts, however often an actor offers its prompt.
#[tokio::test]
async fn prompts_that_never_left_wait_for_the_end_of_a_crash_loop() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    never_left(directory.path(), &machine, false).await;
    let before = machine.asked_to_start().len();
    let begun = Instant::now();
    let hub = looping(directory.path(), &machine, RUN).await;
    let host = home(directory.path()).await;
    let prompts = Arc::new(handler(&hub, &host));
    let mut reasons = Vec::new();
    for session in ACTORS {
        give(&host, session, "drain", &drain()).await;
        let reply = ask(&prompts, leaving(&host, session, Origin::Owner)).await;
        assert_eq!(reply.outcome, EffectOutcome::NotApplied, "{reply:?}");
        reasons.push(reply.result["reason"].as_str().unwrap().to_owned());
        // The actor keeps it, and nobody has to ask for it again.
        assert_eq!(reply.result[KEEPS_REQUEST], json!(true));
        assert_eq!(reply.result[PASSES], json!(true));
        again(&host, session, Origin::Owner).await;
    }
    let asking = offer(&prompts, &host);
    // `begun` was before this process, so its time is not over yet.
    tokio::time::sleep((begun + RUN).saturating_duration_since(Instant::now())).await;
    let during = recorded(&hub, &machine, before, begun);
    let shown = HUBS.map(|session| shows_the_loop(&hub, session));
    assert_eq!(machine.asked_to_start().len(), before, "started: {during}");
    assert_eq!(shown, [true; 2], "{during}");
    assert!(machine.settled().await.is_empty(), "sent: {during}");
    let looped = |reason: &String| reason.contains(CRASH_LOOP);
    assert!(reasons.iter().all(looped), "{reasons:?}");

    each_in_turn(&hub, &machine, (before, begun), asking).await;
    let first = machine.asked_to_start()[before].1 - begun;
    assert!(first >= RUN + Duration::from_secs(14), "{first:?}");
    drop(prompts);
    hub.end(End::Release).await;
}

/// A person made the session by hand with a first prompt, and it left the Hub before
/// that started. The prompt keeps its ID, but the actor sends it.
#[tokio::test]
async fn an_actor_starts_nothing_by_hand_in_a_crash_loop() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = looping(directory.path(), &machine, LONG).await;
    let host = home(directory.path()).await;
    let prompts = handler(&hub, &host);
    let person = signed_in(RequestCaller::Person, true);
    let made = new_session_id(hub.state(), &person, Some("made".into()), Some("go"));
    hub.add_session(&made).await;
    begin(&host, &made).await;
    let request = decided(&host, &made, "initial:made").await;
    let reply = ask(&prompts, request).await;
    assert_eq!(reply.outcome, EffectOutcome::NotApplied, "{reply:?}");
    let reason = reply.result["reason"].as_str().unwrap();
    assert!(reason.contains(CRASH_LOOP), "{reply:?}");
    assert_eq!(machine.launches(), 0);
}
