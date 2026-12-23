use super::{Store, test_support};
use crate::store::{StorageBackend, observed_sql as sql};

/// A schedule is owner-scoped, replaced in place, deferred and claimed only
/// under its own key, and claimed exactly once.
#[allow(clippy::too_many_lines)] // One sequence across replace, defer, claim and cancel.
async fn assert_account_reset_schedules_contract(store: &Store) {
    let (owner, other, account) = ("owner", "other", "acct-1");
    assert_eq!(
        store.account_reset_schedule(owner, account).await.unwrap(),
        None
    );
    store
        .upsert_account_reset_schedule(owner, account, 1_000, "key-a", "sha256:a")
        .await
        .unwrap();
    assert_eq!(
        store.account_reset_schedule(other, account).await.unwrap(),
        None
    );
    assert!(
        store
            .account_reset_schedules(other)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .delete_account_reset_schedule(other, account)
            .await
            .unwrap(),
        None
    );
    // Not due before its time; due at it.
    assert!(
        store
            .due_account_reset_schedules(999, 10)
            .await
            .unwrap()
            .is_empty()
    );
    let due = store.due_account_reset_schedules(1_000, 10).await.unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].idempotency_key, "key-a");
    assert_eq!(due[0].next_attempt_at_ms, 1_000);
    // A pacing wait moves it without counting; a failure counts.
    assert!(
        store
            .defer_account_reset_schedule(owner, account, "key-a", 2_000, false)
            .await
            .unwrap()
    );
    assert!(
        store
            .defer_account_reset_schedule(owner, account, "key-a", 3_000, true)
            .await
            .unwrap()
    );
    let stored = store
        .account_reset_schedule(owner, account)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (stored.next_attempt_at_ms, stored.attempt_count),
        (3_000, 1)
    );
    assert_eq!(stored.fire_at_ms, 1_000);
    // A replacement resets the attempt state and retires the earlier key.
    store
        .upsert_account_reset_schedule(owner, account, 5_000, "key-b", "sha256:b")
        .await
        .unwrap();
    let stored = store
        .account_reset_schedule(owner, account)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            stored.fire_at_ms,
            stored.next_attempt_at_ms,
            stored.attempt_count
        ),
        (5_000, 5_000, 0)
    );
    assert_eq!(stored.authority, "sha256:b");
    assert!(
        !store
            .defer_account_reset_schedule(owner, account, "key-a", 9_000, true)
            .await
            .unwrap()
    );
    assert!(
        !store
            .claim_account_reset_schedule(owner, account, "key-a")
            .await
            .unwrap()
    );
    // Exactly one claim of the current key wins.
    assert!(
        store
            .claim_account_reset_schedule(owner, account, "key-b")
            .await
            .unwrap()
    );
    assert!(
        !store
            .claim_account_reset_schedule(owner, account, "key-b")
            .await
            .unwrap()
    );
    assert_eq!(
        store.account_reset_schedule(owner, account).await.unwrap(),
        None
    );
    // Cancellation removes it.
    store
        .upsert_account_reset_schedule(owner, account, 7_000, "key-c", "sha256:c")
        .await
        .unwrap();
    assert_eq!(store.account_reset_schedules(owner).await.unwrap().len(), 1);
    assert_eq!(
        store
            .delete_account_reset_schedule(owner, account)
            .await
            .unwrap()
            .as_deref(),
        Some("key-c")
    );
    assert!(
        store
            .due_account_reset_schedules(i64::MAX, 10)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn sqlite_account_reset_schedules_contract() {
    assert_account_reset_schedules_contract(&test_support::sqlite().await.store).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_account_reset_schedules_contract() {
    assert_account_reset_schedules_contract(&test_support::postgres().await.store).await;
}

async fn schedule_both(store: &Store) {
    store
        .upsert_account_reset_schedule("owner-r", "acct", 5_000, "named-12345678", "sha256:r")
        .await
        .unwrap();
    let lane = store.upsert_provider_reset("codex", 5_000, "service-87654321");
    lane.await.unwrap();
}

async fn schedules(store: &Store) -> (usize, bool) {
    let named = store.due_account_reset_schedules(i64::MAX, 10).await;
    let service = store.load_provider_reset("codex").await;
    (named.unwrap().len(), service.unwrap().is_some())
}

#[tokio::test]
async fn a_restore_withdraws_every_scheduled_reset_once() {
    use crate::file_origin::DataFile::Main;
    let test = test_support::sqlite().await;
    let store = &test.store;
    let start = async || store.withdraw_resets_after_restore(42).await;
    schedule_both(store).await;
    store.origins().suppose(Main, None);
    assert!(start().await.is_empty());
    assert_eq!(schedules(store).await, (1, true));

    // Equality decides: a restore can bring an older epoch back, or none.
    for epoch in [Some(7), Some(3), None] {
        store.origins().suppose(Main, epoch);
        assert_eq!(start().await, ["account-acct", "codex"]);
        assert_eq!(schedules(store).await, (0, false));
        // What the owner sets after the restore stays at the next start.
        schedule_both(store).await;
        assert!(start().await.is_empty());
        assert_eq!(schedules(store).await, (1, true));
    }
    let logs = store.provider_action_logs(10).await.unwrap();
    assert_eq!(logs.len(), 6);
    assert!(logs.iter().all(|log| log.status == "cancelled"));
    let suffixes: Vec<_> = logs
        .iter()
        .filter_map(|log| log.idempotency_suffix.as_deref())
        .collect();
    assert!(suffixes.contains(&"12345678") && suffixes.contains(&"87654321"));
}

/// Without the check, schedules stay, no timer may run and the owner reads why.
#[tokio::test]
async fn an_unchecked_store_keeps_its_schedules_and_runs_no_timer() {
    use crate::file_origin::DataFile::Main;
    const DAY: i64 = 24 * 60 * 60 * 1000;
    let test = test_support::sqlite_file().await;
    let store = &test.store;
    schedule_both(store).await;
    assert!(!store.reset_timers_may_run());
    let stopped = async |why: &str| {
        assert!(store.withdraw_resets_after_restore(42).await.is_empty());
        assert!(!store.reset_timers_may_run());
        assert_eq!(schedules(store).await, (1, true));
        for scheduled in [true, false] {
            let notice = store.reset_notice("acct", scheduled, 42).await.unwrap();
            assert_eq!(serde_json::json!(notice)["kind"], "paused");
        }
        let logs = store.provider_action_logs(2).await.unwrap();
        let lanes: Vec<_> = logs.iter().map(|log| log.provider.as_str()).collect();
        assert!(lanes.contains(&"account-acct") && lanes.contains(&"codex"));
        for log in logs {
            assert_eq!(log.status, "failed");
            assert!(log.message.contains(why), "{}", log.message);
        }
    };
    stopped("could not tell").await;

    // A restore is known, but the check fails.
    store.origins().suppose(Main, Some(7));
    let StorageBackend::Sqlite(db) = &store.backend else {
        panic!("a Store in a file")
    };
    let note = async |value: &str| {
        let noted = sql::query(
            "INSERT INTO settings(key, value, updated_at_ms) \
             VALUES ('reset_schedules:restore', $1, 0) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        );
        noted.bind(value).execute(&db.pool).await.unwrap();
    };
    note("\"damaged\"").await;
    stopped("check for a restored database failed").await;

    // The next start checks again.
    note("3").await;
    let withdrawn = store.withdraw_resets_after_restore(42).await;
    assert_eq!(withdrawn, ["account-acct", "codex"]);
    assert!(store.reset_timers_may_run());

    // The owner sees why it is gone, for a week or until the next entry.
    let notice = async |scheduled, at| {
        let notice = store.reset_notice("acct", scheduled, at).await.unwrap();
        notice.map(|notice| serde_json::json!(notice)["kind"].clone())
    };
    assert_eq!(notice(false, 43).await, Some("withdrawn".into()));
    assert_eq!(notice(false, 42 + 7 * DAY).await, None);
    assert_eq!(notice(true, 43).await, None);
    let entry = store.append_provider_action_log(
        "account-acct",
        "manual",
        "succeeded",
        "provider_response",
        "Reset",
        None,
        None,
        44,
    );
    entry.await.unwrap();
    assert_eq!(notice(false, 45).await, None);
}

/// Nobody can observe it, so its schedules stay and the timers run.
#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_keeps_its_schedules_over_a_start() {
    let test = test_support::postgres().await;
    schedule_both(&test.store).await;
    let withdrawn = test.store.withdraw_resets_after_restore(42).await;
    assert!(withdrawn.is_empty() && test.store.reset_timers_may_run());
    assert_eq!(schedules(&test.store).await, (1, true));
}
