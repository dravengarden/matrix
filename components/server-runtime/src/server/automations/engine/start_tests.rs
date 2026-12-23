use std::time::{Duration, Instant};

use super::super::super::ledger::tests::{ledger, prepared, rig};
use super::*;
use crate::server::provider_accounts::controls::set_start_gap;

const GAP: Duration = Duration::from_millis(400);
const ACCOUNT: &str = "33333333-3333-4333-8333-333333333333";

/// A prepared run, as if its automation ran on a Claude account.
async fn claude_run(
    ledger: &Ledger,
    slug: &str,
) -> (AutomationRunRecord, AutomationRevisionRecord) {
    let run = prepared(ledger, slug).await;
    let run = ledger.get_automation_run(&run).await.unwrap().unwrap();
    let revision = ledger.get_automation_revision(&run.revision_id).await;
    let mut revision = revision.unwrap().unwrap();
    revision.provider_id = "claude-code".into();
    revision.provider_account_id = Some(ACCOUNT.into());
    (run, revision)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runs_of_an_account_take_turns_and_a_stopped_one_takes_none() {
    let (fixture, _home) = rig().await;
    let (state, ledger) = (&fixture.state, ledger(&fixture.state));
    set_start_gap(&state.accounts, GAP);
    let (first, on) = claude_run(ledger, "first").await;
    let (second, _) = claude_run(ledger, "second").await;
    let (third, mut elsewhere) = claude_run(ledger, "third").await;

    let turn = wait_for_turn(state, ledger, &first, &on).await.unwrap();
    assert!(turn.is_some());
    // Other Providers take none.
    elsewhere.provider_id = "codex".into();
    let other = wait_for_turn(state, ledger, &third, &elsewhere).await;
    assert!(other.unwrap().is_none());

    // The next one waits until the first has sent its prompt.
    let waiting = tokio::spawn({
        let (state, ledger, run, on) = (state.clone(), ledger.clone(), second, on.clone());
        async move {
            let turn = wait_for_turn(&state, &ledger, &run, &on).await;
            (turn.is_some_and(|turn| turn.is_some()), Instant::now())
        }
    });
    tokio::time::sleep(GAP * 2).await;
    assert!(!waiting.is_finished());
    let sent = Instant::now();
    drop(turn);
    let (taken, at) = waiting.await.unwrap();
    assert!(taken);
    assert!(at - sent >= GAP, "{:?}", at - sent);

    // One that is stopped while it waits gives up at once.
    set_start_gap(&state.accounts, Duration::from_secs(600));
    let waiting = tokio::spawn({
        let (state, ledger, run) = (state.clone(), ledger.clone(), third.clone());
        async move { wait_for_turn(&state, &ledger, &run, &on).await.is_none() }
    });
    tokio::time::sleep(GAP).await;
    assert!(!waiting.is_finished());
    let stopped = ledger.request_stop_automation_run(&third.id, "user", third.created_at_ms);
    assert!(stopped.await.unwrap());
    state.automations.notify_stop();
    let gave_up = tokio::time::timeout(Duration::from_secs(20), waiting).await;
    assert!(gave_up.expect("still waiting").unwrap());
}
