//! Account controls (`crate::account_controls`) against a real store of each
//! backend: revision-checked state changes with their fences in one
//! transaction and automatic raises with their stop fences.

use super::test_support;
use crate::account_controls::{AccountState, FenceState};
use crate::provider_account::AccountFenceAction;
use crate::store::Store;
use crate::store::account_controls::{Raise, StateChange};
use rand::{Rng as _, SeedableRng as _, rngs::StdRng, seq::SliceRandom as _};
use std::fmt::Write as _;

const ACCOUNT: &str = "11111111-1111-4111-8111-111111111111";

fn change(
    state: AccountState,
    expected_revision: Option<i64>,
    fence: Option<(AccountFenceAction, &[String])>,
) -> StateChange<'_> {
    StateChange {
        account_id: ACCOUNT,
        owner_user_id: "owner",
        provider_id: "antigravity",
        state,
        reason: "reason\u{0}with control",
        until_ms: None,
        expected_revision,
        fence,
        now_ms: 10,
    }
}

pub(in crate::store) async fn state_contract(store: &Store) {
    let machines = vec!["ovh".to_owned(), "hawk".to_owned()];
    // The kill switch: the state and its fences commit together.
    let blocked = store
        .set_account_state(&change(
            AccountState::Blocked,
            Some(0),
            Some((AccountFenceAction::Stop, &machines)),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (blocked.revision, blocked.reason.as_str()),
        (1, "reasonwith control")
    );
    // A stale owner revision is refused, an automatic change is not.
    assert!(
        store
            .set_account_state(&change(AccountState::Ok, Some(0), None))
            .await
            .unwrap()
            .is_none()
    );
    let fences = store.account_fences().await.unwrap();
    assert_eq!(fences.len(), 2);
    assert!(fences.iter().all(
        |fence| fence.state == FenceState::Pending && fence.action == AccountFenceAction::Stop
    ));
    let stop = &fences[0];
    // Only the same pending operation is confirmed.
    let mut other = stop.clone();
    other.operation_id = "account-fence-other".into();
    assert!(
        !store
            .record_account_fence(&other, true, "", 11)
            .await
            .unwrap()
    );
    assert!(
        store
            .record_account_fence(stop, true, "", 11)
            .await
            .unwrap()
    );
    assert!(
        !store
            .record_account_fence(stop, true, "", 12)
            .await
            .unwrap()
    );
    let unblocked = store
        .set_account_state(&change(
            AccountState::Ok,
            Some(1),
            Some((AccountFenceAction::Admit, &machines)),
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unblocked.revision, 2);
    let fences = store.account_fences().await.unwrap();
    assert!(
        fences
            .iter()
            .all(|fence| fence.action == AccountFenceAction::Admit
                && fence.state == FenceState::Pending
                && fence.operation_id != stop.operation_id)
    );
    let controls = store.account_controls().await.unwrap();
    assert_eq!(controls.len(), 1);
    assert_eq!(controls[0].state, AccountState::Ok);
}

fn raise<'a>(
    state: (AccountState, &'a str, Option<i64>),
    stop_units: bool,
    machines: &'a [String],
) -> Raise<'a> {
    Raise {
        account_id: ACCOUNT,
        owner_user_id: "owner",
        provider_id: "antigravity",
        state,
        stop_units,
        machines,
        now_ms: 20,
    }
}

/// An automatic raise is one transaction: a more severe state (above all the
/// owner's block) is kept, and the stop fences commit with the state.
pub(in crate::store) async fn raise_contract(store: &Store) {
    let machines = vec!["ovh".to_owned()];
    let before = store.account_control(ACCOUNT).await.unwrap().unwrap();
    assert_eq!((before.state, before.revision), (AccountState::Ok, 2));
    // The owner blocks; a backend signal keeps the block but still queues
    // its stop fences.
    store
        .set_account_state(&change(AccountState::Blocked, Some(2), None))
        .await
        .unwrap()
        .unwrap();
    assert!(
        store
            .raise_account_state(&raise(
                (
                    AccountState::NeedsAttention,
                    "policy_violation:read_file",
                    None
                ),
                true,
                &machines,
            ))
            .await
            .unwrap()
    );
    let control = store.account_control(ACCOUNT).await.unwrap().unwrap();
    assert_eq!(
        (control.state, control.revision),
        (AccountState::Blocked, 4)
    );
    let fence = store
        .account_fences()
        .await
        .unwrap()
        .into_iter()
        .find(|fence| fence.machine_id == "ovh")
        .unwrap();
    assert_eq!(
        (fence.action, fence.state),
        (AccountFenceAction::Stop, FenceState::Pending)
    );
    // A lower automatic state never replaces a more severe one.
    store
        .set_account_state(&change(AccountState::Suspended, Some(4), None))
        .await
        .unwrap()
        .unwrap();
    assert!(
        !store
            .raise_account_state(&raise(
                (AccountState::RateLimited, "rate_limited", Some(99)),
                false,
                &machines,
            ))
            .await
            .unwrap()
    );
    let control = store.account_control(ACCOUNT).await.unwrap().unwrap();
    assert_eq!(
        (control.state, control.revision),
        (AccountState::Suspended, 5)
    );
    // An equal or more severe one is written.
    store
        .set_account_state(&change(AccountState::Ok, Some(5), None))
        .await
        .unwrap()
        .unwrap();
    assert!(
        store
            .raise_account_state(&raise(
                (AccountState::RateLimited, "rate_limited", Some(99)),
                false,
                &machines,
            ))
            .await
            .unwrap()
    );
    let control = store.account_control(ACCOUNT).await.unwrap().unwrap();
    assert_eq!(
        (control.state, control.until_ms),
        (AccountState::RateLimited, Some(99))
    );
}

/// Reasons that reach the store: Claude holds, quota limits of each scope, an
/// owner's action, and text that has to be cut.
const REASONS: [&str; 14] = [
    "login_rejected:3:hawk",
    "login_rejected:4:hawk",
    "login_rejected:4:falcon",
    "unknown_login_rejected",
    "verification_required",
    "account_on_hold",
    "rate_limited",
    "rate_limited:gemini",
    "rate_limited:claude_gpt",
    "rate_limited:argon",
    "signed_in_again",
    "owner_clear",
    "",
    "bell\u{7} and newline\n",
];

/// Random changes and raises, with every answer and every stored row.
async fn random_transitions(store: &Store, seed: u64) -> String {
    let mut random = StdRng::seed_from_u64(seed);
    let accounts = [ACCOUNT, "22222222-2222-4222-8222-222222222222"];
    let oversized = "\u{e9}\t".repeat(300);
    let machines = ["falcon", "hawk", "ovh"].map(str::to_owned);
    let mut log = String::new();
    for step in 0..600_i64 {
        let now_ms = 1_000 + step * 10;
        let account_id = *accounts.choose(&mut random).unwrap();
        let state = *AccountState::ALL.choose(&mut random).unwrap();
        let reason = if random.gen_bool(0.05) {
            oversized.as_str()
        } else {
            REASONS.choose(&mut random).unwrap()
        };
        // Around now, so that a running limit and an ended one both occur.
        let until_ms = random
            .gen_bool(0.6)
            .then(|| now_ms + random.gen_range(-50..200));
        let machines = &machines[..random.gen_range(0..=machines.len())];
        if random.gen_bool(0.3) {
            let current = store.account_control(account_id).await.unwrap();
            let current = current.map_or(0, |control| control.revision);
            let expected_revision =
                [None, Some(current), Some(current - 1)][random.gen_range(0..3)];
            let fence = [
                None,
                Some((AccountFenceAction::Stop, machines)),
                Some((AccountFenceAction::Admit, machines)),
            ][random.gen_range(0..3)];
            let written = store
                .set_account_state(&StateChange {
                    account_id,
                    owner_user_id: "owner",
                    provider_id: "claude-code",
                    state,
                    reason,
                    until_ms,
                    expected_revision,
                    fence,
                    now_ms,
                })
                .await
                .unwrap();
            writeln!(log, "{step} set {written:?}").unwrap();
        } else {
            let written = store
                .raise_account_state(&Raise {
                    account_id,
                    owner_user_id: "owner",
                    provider_id: "claude-code",
                    state: (state, reason, until_ms),
                    stop_units: random.gen_bool(0.2),
                    machines,
                    now_ms,
                })
                .await
                .unwrap();
            writeln!(log, "{step} raise {written}").unwrap();
        }
        let controls = store.account_controls().await.unwrap();
        let fences = store.account_fences().await.unwrap();
        writeln!(log, "{controls:?} {fences:?}").unwrap();
    }
    log
}

/// Written down before the decision left the SQL code. A different digest
/// means that an account is held, released or fenced differently than before.
pub(in crate::store) async fn transitions_as_always(stores: &[&Store]) {
    let mut log = String::new();
    for (seed, store) in (0..).zip(stores) {
        log += &random_transitions(store, seed).await;
    }
    for answer in ["raise true", "raise false", "set None", "set Some"] {
        assert!(log.matches(answer).count() > 100, "{answer}");
    }
    assert_eq!(
        crate::digest::hex_sha256(log.as_bytes()),
        "ec1ba2cadf7ad260d2158e5b45cf3519657996084e87937933f75a03c623a173"
    );
}

#[tokio::test]
async fn random_transitions_store_what_they_always_stored() {
    let mut fixtures = Vec::new();
    for _ in 0..4 {
        fixtures.push(test_support::sqlite().await);
    }
    let stores: Vec<_> = fixtures.iter().map(|fixture| &fixture.store).collect();
    transitions_as_always(&stores).await;
}

#[tokio::test]
async fn sqlite_account_controls_follow_their_storage_contract() {
    let fixture = test_support::sqlite().await;
    state_contract(&fixture.store).await;
    raise_contract(&fixture.store).await;
    assert!(
        fixture
            .store
            .account_native_machines(ACCOUNT)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_account_controls_follow_their_storage_contract() {
    let fixture = test_support::postgres().await;
    state_contract(&fixture.store).await;
    raise_contract(&fixture.store).await;
    assert!(
        fixture
            .store
            .account_native_machines(ACCOUNT)
            .await
            .unwrap()
            .is_empty()
    );
}
