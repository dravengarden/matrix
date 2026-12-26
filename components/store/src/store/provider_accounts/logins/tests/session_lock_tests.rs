//! The row of the session is locked and compared, and nothing else is read for it.
use super::*;
use crate::store::provider_accounts::transitions::{Intent, Request as Transition};
use sqlx::Row as _;
use std::time::Duration;

type Fixture = SqliteNativeDonorFixture;

async fn admitted(fx: &Fixture) -> Result<Option<u64>> {
    fx.store
        .with_native_session_launch_binding(
            fx.owner,
            "op-1",
            &fx.comp1,
            &fx.session,
            |donor| async move { Ok(donor) },
        )
        .await
}

#[tokio::test]
async fn the_lock_of_a_session_opens_no_other_table() {
    let fx = setup_sqlite_native_donor_fixture().await;
    let db = &fx.store.sqlite().pool;
    let source = include_str!("../native_admission.rs");
    let locks: Vec<_> = source
        .split("sql::query(\"")
        .filter_map(|rest| rest.split_once("\")"))
        .map(|(statement, _)| statement)
        .filter(|statement| {
            statement.starts_with("UPDATE sessions SET ")
                && statement.ends_with(" AND provider_auth_generation=$8")
        })
        .collect();
    assert_eq!(locks.len(), 2, "of a launch and of a transition");
    for lock in locks {
        let explain = format!("EXPLAIN {lock}");
        let mut plan = sql::query(&explain);
        for value in ["s", "o", "a", "m", "p", "v", "d", "1"] {
            plan = plan.bind(value);
        }
        let mut opened = std::collections::BTreeSet::new();
        for step in plan.fetch_all(db).await.unwrap() {
            if matches!(step.get::<&str, _>("opcode"), "OpenRead" | "OpenWrite") {
                let table: String =
                    sql::query_scalar("SELECT tbl_name FROM sqlite_master WHERE rootpage=$1")
                        .bind(step.get::<i64, _>("p2"))
                        .fetch_one(db)
                        .await
                        .unwrap();
                opened.insert(table);
            }
        }
        assert_eq!(opened, ["sessions".to_owned()].into(), "{lock}");
    }
}

/// Change each part of the stored binding in turn, and put it back after each attempt.
async fn refused_with_any_other_binding(fx: &Fixture, attempt: impl AsyncFn() -> String) {
    let db = &fx.store.sqlite().pool;
    enroll_binding_machine(&fx.store, "another-machine").await;
    for (column, other) in [
        ("owner_user_id", "NULL"),
        ("provider_account_id", "'default'"),
        ("machine_id", "'another-machine'"),
        ("provider", "'codex'"),
        ("provider_version", "'2.0.0'"),
        ("provider_generation_digest", "'sha256:other'"),
        ("provider_auth_generation", "7"),
    ] {
        let read = format!("SELECT quote({column}) FROM sessions WHERE id='sess-gen1'");
        let before: String = sql::query_scalar(&read).fetch_one(db).await.unwrap();
        assert_ne!(before, other);
        let change =
            |value: &str| format!("UPDATE sessions SET {column}={value} WHERE id='sess-gen1'");
        sql::query(&change(other)).execute(db).await.unwrap();
        let refused = attempt().await;
        assert_eq!(refused, "native_session_binding_changed", "{column}");
        sql::query(&change(&before)).execute(db).await.unwrap();
    }
}

#[tokio::test]
async fn a_session_with_another_binding_is_refused() {
    let fx = setup_sqlite_native_donor_fixture().await;
    assert_eq!(admitted(&fx).await.unwrap(), None);
    refused_with_any_other_binding(&fx, async || admitted(&fx).await.unwrap_err().to_string())
        .await;
    assert_eq!(admitted(&fx).await.unwrap(), None);
    let off = Mutation {
        expected_revision: fx.reg_rev,
        change: Change::SetEnabled {
            id: fx.input.account_id.clone(),
            enabled: false,
        },
    };
    let off = fx.store.mutate_provider_accounts(fx.owner, "off", &off);
    assert!(matches!(off.await.unwrap(), MutationResult::Applied(_)));
    let refused = admitted(&fx).await.unwrap_err().to_string();
    assert_eq!(refused, "native_binding_changed");
}

#[tokio::test]
async fn nobody_else_writes_while_the_session_is_locked() {
    let fx = setup_sqlite_native_donor_fixture().await;
    let db = &fx.store.sqlite().pool;
    let mut other = Box::pin(
        sql::query("UPDATE sessions SET provider_auth_generation=2 WHERE id='sess-gen1'")
            .execute(db),
    );
    let early = &mut other;
    fx.store
        .with_native_session_launch_binding(
            fx.owner,
            "op-1",
            &fx.comp1,
            &fx.session,
            move |_| async move {
                let waits = tokio::time::timeout(Duration::from_millis(200), early).await;
                assert!(waits.is_err(), "it was written during the admission");
                Ok(())
            },
        )
        .await
        .unwrap();
    other.await.unwrap();
    assert!(admitted(&fx).await.is_err());
}

/// To the second sign-in, which is made here.
async fn transition(fx: &Fixture) -> Intent {
    let claim = (fx.store)
        .claim_native_provider_login(fx.owner, "op-2", &fx.input)
        .await
        .unwrap();
    let target = fx.completion(&claim.receipt.request_id, 2, "contract-v1");
    fx.store
        .record_native_login_completion(fx.owner, "op-2", &target)
        .await
        .unwrap();
    fx.store
        .bind_native_login_identity(fx.owner, "op-2", &target, fx.reg_rev)
        .await
        .unwrap();
    Intent {
        request: Transition {
            session_id: fx.session.id.clone(),
            account_id: fx.input.account_id.clone(),
            machine_id: fx.machine_id.into(),
            provider: "claude-code".into(),
            from_version: fx.input.provider_version.clone(),
            from_digest: fx.input.generation_digest.clone(),
            from_generation: 1,
            target_login_operation: "op-2".into(),
        },
        target,
    }
}

#[tokio::test]
async fn a_transition_of_a_session_with_another_binding_is_refused() {
    let fx = setup_sqlite_native_donor_fixture().await;
    let intent = transition(&fx).await;
    let plan = || {
        fx.store
            .plan_native_session_transition(fx.owner, "move", &intent)
    };
    refused_with_any_other_binding(&fx, async || plan().await.unwrap_err().to_string()).await;
    plan().await.unwrap();
}

#[tokio::test]
async fn one_of_two_transitions_gets_the_session() {
    let fx = setup_sqlite_native_donor_fixture().await;
    let intent = transition(&fx).await;
    let mut stale = intent.clone();
    stale.request.from_version = "0.9.0".into();
    let refused = fx
        .store
        .plan_native_session_transition(fx.owner, "stale", &stale);
    let refused = refused.await.unwrap_err().to_string();
    assert_eq!(refused, "native_session_binding_changed");
    let (one, two) = tokio::join!(
        fx.store
            .plan_native_session_transition(fx.owner, "one", &intent),
        fx.store
            .plan_native_session_transition(fx.owner, "two", &intent),
    );
    assert!(one.is_ok() != two.is_ok(), "{one:?} {two:?}");
}
