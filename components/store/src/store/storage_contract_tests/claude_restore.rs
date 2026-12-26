//! After a restore every named Claude account is held, once per restore and in
//! one transaction with the note of what was dealt with.

use super::test_support;
use crate::account_controls::AccountState::{self, Blocked, Ok as Open, RateLimited};
use crate::account_controls::claude_hold::{self, RESTORED};
use crate::file_origin::DataFile::{Ledger, Main};
use crate::store::Store;
use crate::store::account_controls::{Raise, StateChange};
use crate::store::provider_accounts::{Change, Mutation, MutationResult};

const HELD: AccountState = AccountState::VerificationRequired;
/// Used by a session, but not in any registry.
const UNKNOWN: &str = "22222222-2222-4222-8222-222222222222";

async fn account(store: &Store, provider: &str, revision: i64) -> String {
    let change = Change::Create {
        provider_id: provider.into(),
        label: format!("{provider} {revision}"),
    };
    let input = Mutation {
        expected_revision: revision,
        change,
    };
    let operation = format!("create-{revision}");
    let done = store.mutate_provider_accounts("owner", &operation, &input);
    let MutationResult::Applied(receipt) = done.await.unwrap() else {
        panic!("the account was not created")
    };
    receipt.account_id.as_str().to_owned()
}

async fn set(store: &Store, account: &str, state: AccountState, reason: &str) {
    let change = StateChange {
        account_id: account,
        owner_user_id: "owner",
        provider_id: "claude-code",
        state,
        reason,
        until_ms: None,
        expected_revision: None,
        fence: None,
        now_ms: 1,
    };
    store.set_account_state(&change).await.unwrap().unwrap();
}

async fn state(store: &Store, account: &str) -> Option<(AccountState, String)> {
    let control = store.account_control(account).await.unwrap()?;
    Some((control.state, control.reason))
}

/// How many accounts changed.
async fn start(store: &Store) -> usize {
    let used = [(
        UNKNOWN.to_owned(),
        ("other".to_owned(), "claude-code".to_owned()),
    )];
    let changed = store.hold_claude_after_restore(&used, 2).await;
    changed.unwrap().len()
}

async fn a_restore_holds_every_claude_account_once(store: &Store) {
    let mut claude = Vec::new();
    for revision in 0..5 {
        claude.push(account(store, "claude-code", revision).await);
    }
    let codex = account(store, "codex", 5).await;
    let [fresh, limited, login, person, blocked] = &claude[..] else {
        unreachable!()
    };
    let rejected = claude_hold::login_reason("mach-a", 4);
    set(store, limited, RateLimited, "rate_limited").await;
    set(store, login, HELD, &rejected).await;
    set(store, person, HELD, "account_on_hold").await;
    set(store, blocked, Blocked, "owner_block").await;
    let origins = store.origins();
    origins.suppose(Main, None);
    origins.suppose(Ledger, None);
    assert_eq!(start(store).await, 0);
    assert_eq!(state(store, fresh).await, None);

    origins.suppose(Main, Some(5));
    assert_eq!(start(store).await, 4);
    let restored = Some((HELD, RESTORED.to_owned()));
    for account in [fresh, limited, login, UNKNOWN] {
        assert_eq!(state(store, account).await, restored);
    }
    let kept = Some((HELD, "account_on_hold".to_owned()));
    assert_eq!(state(store, person).await, kept);
    let kept = Some((Blocked, "owner_block".to_owned()));
    assert_eq!(state(store, blocked).await, kept);
    assert_eq!(state(store, &codex).await, None);

    // A rejected sign-in, which a newer one would end, does not take over.
    let late = Raise {
        account_id: fresh,
        owner_user_id: "owner",
        provider_id: "claude-code",
        state: (HELD, &rejected, None),
        stop_units: false,
        machines: &[],
        now_ms: 3,
    };
    assert!(!store.raise_account_state(&late).await.unwrap());
    assert_eq!(state(store, fresh).await, restored);

    // The owner's release stays, until either file is restored again, also to a
    // time that knows an older restore or none.
    set(store, fresh, Open, "owner_clear").await;
    assert_eq!(start(store).await, 0);
    for (main, ledger) in [
        (Some(5), Some(7)),
        (Some(3), Some(7)),
        (None, Some(7)),
        (None, None),
    ] {
        origins.suppose(Main, main);
        origins.suppose(Ledger, ledger);
        assert_eq!(start(store).await, 1, "{main:?} {ledger:?}");
        assert_eq!(state(store, fresh).await, restored);
        set(store, fresh, Open, "owner_clear").await;
        assert_eq!(start(store).await, 0, "{main:?} {ledger:?}");
    }
}

#[tokio::test]
async fn sqlite_a_restore_holds_every_claude_account_once() {
    a_restore_holds_every_claude_account_once(&test_support::sqlite().await.store).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_a_restore_holds_every_claude_account_once() {
    a_restore_holds_every_claude_account_once(&test_support::postgres().await.store).await;
}

/// A start after which the owner releases `account`; whether it was held.
async fn start_and_release(store: &Store, account: &str) -> bool {
    start(store).await;
    let held = state(store, account).await.is_some_and(|it| it.0 == HELD);
    set(store, account, Open, "owner_clear").await;
    held
}

async fn an_unobserved_file_holds_once(store: &Store) {
    let account = account(store, "claude-code", 0).await;
    let origins = store.origins();
    let home = tempfile::tempdir().unwrap();
    origins.locate(home.path().to_owned());
    // With a Home the ledger should have been observed.
    origins.suppose(Main, Some(5));
    assert!(start_and_release(store, &account).await);
    assert!(!start_and_release(store, &account).await);
    // Observed again: the restore meanwhile was not seen before.
    origins.suppose(Ledger, Some(7));
    assert!(start_and_release(store, &account).await);
    assert!(!start_and_release(store, &account).await);
    // Not observed is a reason again, once, and does not forget the 7.
    origins.forget(Ledger);
    assert!(start_and_release(store, &account).await);
    assert!(!start_and_release(store, &account).await);
    // The other file still counts.
    origins.suppose(Main, Some(6));
    assert!(start_and_release(store, &account).await);
    origins.suppose(Ledger, Some(7));
    assert!(!start_and_release(store, &account).await);
    // That it was observed ended the note.
    origins.forget(Ledger);
    assert!(start_and_release(store, &account).await);
}

#[tokio::test]
async fn sqlite_an_unobserved_file_holds_once() {
    an_unobserved_file_holds_once(&test_support::sqlite().await.store).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_an_unobserved_file_holds_once() {
    an_unobserved_file_holds_once(&test_support::postgres().await.store).await;
}

#[tokio::test]
async fn without_a_home_the_ledger_does_not_count() {
    let fixture = test_support::sqlite().await;
    let store = &fixture.store;
    let account = account(store, "claude-code", 0).await;
    store.origins().suppose(Main, None);
    assert_eq!(start(store).await, 0);
    // Nobody observes the main Store either then, which holds once.
    store.origins().forget(Main);
    assert!(start_and_release(store, &account).await);
    assert!(!start_and_release(store, &account).await);
}

#[tokio::test]
async fn a_hold_that_cannot_be_noted_changes_nothing_and_is_repeated() {
    let fixture = test_support::sqlite().await;
    let store = &fixture.store;
    let account = account(store, "claude-code", 0).await;
    store.origins().suppose(Main, Some(5));
    store.origins().suppose(Ledger, None);
    let refuse = "CREATE TRIGGER refuse BEFORE INSERT ON provider_account_restores \
                  BEGIN SELECT RAISE(ABORT, 'refused'); END";
    store.execute_for_test(refuse).await.unwrap();
    assert!(store.hold_claude_after_restore(&[], 2).await.is_err());
    assert_eq!(state(store, &account).await, None);
    store.execute_for_test("DROP TRIGGER refuse").await.unwrap();
    assert_eq!(
        store.hold_claude_after_restore(&[], 2).await.unwrap(),
        ["owner"]
    );
}
