//! Resets of several accounts that become possible at the same moment. They leave
//! one after the other, each two starts of the Provider's spacing after the last.
use super::*;

const ACCOUNTS: [&str; 4] = ["one", "two", "three", "four"];
/// The timer's look while a minute passes.
const STEP: i64 = MINUTE;
/// The clock runs on while a step is prepared.
const SLACK_MS: i64 = 5_000;

impl Scene {
    /// Kill the Controller and let time pass, also for the schedules.
    async fn later(&mut self, ms: i64) {
        self.restart(ms);
        self.sql(&format!(
            "UPDATE provider_account_reset_schedules
             SET fire_at_ms = fire_at_ms - {ms}, next_attempt_at_ms = next_attempt_at_ms - {ms}"
        ))
        .await;
    }

    async fn hold_all(&mut self, state: AccountState) {
        for account in self.accounts.clone() {
            self.account = account;
            self.hold(state).await;
        }
    }

    async fn schedules_left(&self) -> usize {
        let store = self.state.store.as_ref().unwrap();
        store.account_reset_schedules("owner").await.unwrap().len()
    }
}

/// Held together and released together, their hour not over. Restarting in every
/// minute is the worst case: nothing in memory paces them.
#[tokio::test]
async fn resets_of_accounts_released_together_leave_one_after_the_other() {
    let mut scene = Scene::with_accounts(&ACCOUNTS).await;
    scene.checked_for_a_restore().await;
    for account in scene.accounts.clone() {
        scene.account = account;
        scene.later(5 * MINUTE).await;
        scene.poll().await;
    }
    for account in scene.accounts.clone() {
        scene.account = account;
        scene.schedule_reset().await;
    }
    scene.hold_all(AccountState::Blocked).await;
    scene.look_for_resets().await;
    scene.later(2 * MINUTE).await;
    scene.look_for_resets().await;
    assert_eq!(scene.requests.lock().resets, 0);
    assert_eq!(scene.schedules_left().await, ACCOUNTS.len());

    scene.hold_all(AccountState::Ok).await;
    scene.requests.lock().starts.clear();
    let spacing = scene.state.usage.limiter.spacing_ms();
    assert!(spacing >= MINUTE, "{spacing}");
    // Each start at its time since the release.
    let (mut starts, mut passed) = (Vec::new(), 0);
    while passed < 50 * MINUTE {
        scene.look_for_resets().await;
        let new = std::mem::take(&mut scene.requests.lock().starts);
        assert!(new.len() <= 1, "a burst after {passed} ms: {new:?}");
        starts.extend(new.into_iter().map(|(at, reset)| (at + passed, reset)));
        scene.later(STEP).await;
        passed += STEP;
    }

    for pair in starts.windows(2) {
        let (at, reset) = pair[0];
        // A reset is charged as two starts, the second after the identity read.
        let needs = spacing * if reset { 2 } else { 1 };
        let waited = pair[1].0 - at;
        assert!(waited >= needs - SLACK_MS, "{waited} ms, {starts:?}");
    }
    assert_eq!(scene.schedules_left().await, 0);
    let seen = scene.requests.lock();
    let mut ids = seen.reset_ids.clone();
    ids.sort();
    ids.dedup();
    assert_eq!((seen.resets, ids.len()), (ACCOUNTS.len(), ACCOUNTS.len()));
}
