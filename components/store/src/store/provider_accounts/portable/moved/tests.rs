use super::super::tests::{OWNER, fixture, mutate};
use super::*;
use crate::store::provider_accounts::portable::{PortableCall, SignInLogin, Use};
use crate::store::provider_accounts::{Change, Mutation, MutationResult};
use crate::store::provider_accounts::{grants::Prepare, logins::NativeCompletion};
use futures::{FutureExt as _, future::BoxFuture};
use std::time::Duration;

struct Moved {
    store: Store,
    account: ProviderAccountId,
    root: tempfile::TempDir,
}

impl Moved {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (store, _) = fixture(root.path()).await;
        store.execute_for_test("INSERT INTO machines(id,display_name,connection_mode,platform,architecture,status) VALUES ('host-a','host-a','outbound_wss','linux','x86_64','offline')").await.unwrap();
        let owner = crate::store::ProductUser {
            id: OWNER.into(),
            username: "owner".into(),
            password_algo: "fixture".into(),
            password_hash: "fixture".into(),
            created_at_ms: 0,
            updated_at_ms: 0,
            disabled_at_ms: None,
        };
        store.insert_user(&owner).await.unwrap();
        let create = Change::Create {
            provider_id: "codex-deepseek".into(),
            label: "fixture".into(),
        };
        let account = mutate(&store, "create", 0, create).await.account_id;
        let it = Self {
            store,
            account,
            root,
        };
        it.run("INSERT INTO sessions(id,provider,machine_id,cwd,title,origin,status,next_seq,system,owner_user_id,provider_account_id,provider_auth_generation,created_at_ms) VALUES ('s','codex-deepseek','host-a','/tmp','t','web','running',0,0,$1,$2,1,0)").await;
        it
    }

    /// $1 is the owner and $2 the account.
    async fn run(&self, query: &'static str) {
        let StorageBackend::Sqlite(db) = &self.store.backend else {
            unreachable!()
        };
        sql::query(query)
            .bind(OWNER)
            .bind(self.account.as_str())
            .execute(&db.pool)
            .await
            .unwrap();
    }

    fn of(&self) -> AccountUse<'_> {
        AccountUse {
            session: "s",
            owner_user: OWNER,
            account: &self.account,
            machine: "host-a",
            provider: "codex-deepseek",
            // The main Store still has 1.
            auth_generation: 2,
        }
    }

    /// Why `action` did not run.
    async fn refused(&self, of: AccountUse<'_>) -> String {
        let ran = self.store.with_account_of_moved_session(
            of,
            |_| true,
            || async { panic!("it must not run") },
        );
        let refused: Result<()> = ran.await;
        refused.unwrap_err().to_string()
    }
}

#[tokio::test]
async fn it_is_the_account_of_the_session_or_nothing_runs() {
    let it = Moved::new().await;
    let done = it
        .store
        .with_account_of_moved_session(it.of(), |_| true, || async { Ok(7) });
    assert_eq!(done.await.unwrap(), 7);
    let default = ProviderAccountId::default();
    let of = AccountUse {
        account: &default,
        ..it.of()
    };
    assert_eq!(it.refused(of).await, "named_account_required");
    let changed = "moved_session_binding_changed";
    for (of, why) in [
        (
            AccountUse {
                session: "other",
                ..it.of()
            },
            changed,
        ),
        (
            AccountUse {
                machine: "other",
                ..it.of()
            },
            changed,
        ),
        (
            AccountUse {
                provider: "codex",
                ..it.of()
            },
            changed,
        ),
        (
            AccountUse {
                owner_user: "other",
                ..it.of()
            },
            "account_unavailable",
        ),
        (
            AccountUse {
                auth_generation: 0,
                ..it.of()
            },
            "account_generation_required",
        ),
    ] {
        assert_eq!(it.refused(of).await, why, "{of:?}");
    }
    let run: Result<()> = it
        .store
        .with_account_of_moved_session(
            it.of(),
            |_| false,
            || async { panic!("it serves another provider") },
        )
        .await;
    assert_eq!(run.unwrap_err().to_string(), "account_unavailable");
    let off = Change::SetEnabled {
        id: it.account.clone(),
        enabled: false,
    };
    mutate(&it.store, "off", 1, off).await;
    assert_eq!(it.refused(it.of()).await, "account_unavailable");
}

#[tokio::test]
async fn a_sign_in_that_is_tied_to_one_machine_is_refused() {
    let it = Moved::new().await;
    it.run("INSERT INTO provider_login_operations(owner_user_id,operation_id,request_hash,request_id,value) VALUES ($1,'o','h','r',json_object('native_generation',2,'cancel_requested',json('true'),'input',json_object('account_id',$2,'machine_id','host-a')))").await;
    assert_eq!(it.refused(it.of()).await, "native_sign_in_refused");
    let newer = AccountUse {
        auth_generation: 3,
        ..it.of()
    };
    let done = it
        .store
        .with_account_of_moved_session(newer, |_| true, || async { Ok(()) });
    done.await.unwrap();
}

#[tokio::test]
async fn a_revocation_waits_for_the_write_and_a_failed_write_frees_the_lock() {
    let it = Moved::new().await;
    let id = it.account.clone();
    let mut revoke = Box::pin(mutate(
        &it.store,
        "revoke",
        1,
        Change::BeginRevocation { id },
    ));
    let early = &mut revoke;
    let action = move || async move {
        let waits = tokio::time::timeout(Duration::from_millis(200), early).await;
        assert!(waits.is_err(), "it ended during the write");
        anyhow::bail!("the connection is lost")
    };
    let run: Result<()> = it
        .store
        .with_account_of_moved_session(it.of(), |_| true, action)
        .await;
    assert_eq!(run.unwrap_err().to_string(), "the connection is lost");
    revoke.await;
    assert_eq!(it.refused(it.of()).await, "account_unavailable");
}

/// It never ends by itself, as with a Machine that reads nothing more.
#[tokio::test]
async fn a_write_without_an_end_stops_no_other_owner_and_yields_to_a_change() {
    let it = Moved::new().await;
    let (store, id) = (it.store.clone(), it.account.clone());
    let (tell, told) = tokio::sync::oneshot::channel();
    let action = move || async move {
        let create = Mutation {
            expected_revision: 0,
            change: Change::Create {
                provider_id: "codex-deepseek".into(),
                label: "another".into(),
            },
        };
        let other = store.mutate_provider_accounts("another-owner", "create", &create);
        let other = tokio::time::timeout(Duration::from_millis(900), other).await;
        assert!(matches!(other, Ok(Ok(MutationResult::Applied(_)))));
        let change = Change::SetEnabled { id, enabled: false };
        let off = tokio::spawn(async move { mutate(&store, "off", 1, change).await });
        tell.send(off).unwrap();
        std::future::pending().await
    };
    let run = (it.store).with_account_of_moved_session(it.of(), |_| true, action);
    let run: Result<()> = tokio::time::timeout(Duration::from_secs(5), run)
        .await
        .unwrap();
    assert_eq!(run.unwrap_err().to_string(), "account_change_waits");
    told.await.unwrap().await.unwrap();
    assert_eq!(it.refused(it.of()).await, "account_unavailable");
}

#[tokio::test]
async fn no_key_is_stored_during_the_write() {
    let it = Moved::new().await;
    let store = &it.store;
    let action = || async {
        let soon = Duration::from_millis(200);
        let key = store.with_portable_account(
            OWNER,
            &it.account,
            Use::Commit,
            PortableCall::Vault,
            |_| true,
            || async { Ok(()) },
        );
        assert!(tokio::time::timeout(soon, key).await.is_err());
        let identity = crate::provider_account::NativeIdentity {
            authority: "fixture".into(),
            subject: "fixture".into(),
            tenant: None,
        };
        let login = SignInLogin {
            request_id: "none",
            machine_id: "host-a",
        };
        let sign_in = store.commit_subscription_sign_in(
            OWNER,
            &it.account,
            &identity,
            login,
            || Ok(()),
            |generation| Ok(((), generation)),
        );
        assert!(tokio::time::timeout(soon, sign_in).await.is_err());
        Ok(())
    };
    let run = store.with_account_of_moved_session(it.of(), |_| true, action);
    run.await.unwrap();
}

#[tokio::test]
async fn an_account_that_can_be_held_is_refused() {
    let it = Moved::new().await;
    for provider in crate::provider_account::ACCOUNT_CONTROL_PROVIDERS {
        let of = AccountUse {
            provider,
            ..it.of()
        };
        assert_eq!(it.refused(of).await, "account_holds_unsupported");
    }
}

/// Each of them writes the registry of the owner, whatever it changes in it.
#[tokio::test]
async fn every_other_writer_of_the_accounts_waits_for_the_write() {
    let it = Moved::new().await;
    let store = &it.store;
    let identity = crate::provider_account::NativeIdentity {
        authority: "fixture".into(),
        subject: "fixture".into(),
        tenant: None,
    };
    let grant = Prepare {
        expected_revision: 1,
        account_id: it.account.clone(),
        provider_id: "codex-deepseek".into(),
        machine_id: "host-a".into(),
        recipient_fingerprint: "a".repeat(64),
        candidate_fingerprint: "b".repeat(64),
        expected_generation: 0,
        identity: identity.clone(),
    };
    let completion = NativeCompletion {
        machine_id: "host-a".into(),
        recipient_fingerprint: "a".repeat(64),
        profile: crate::provider_account::NativeProfileReceipt {
            account_id: it.account.clone(),
            provider_id: "codex-deepseek".into(),
            request_id: "none".into(),
            generation: 1,
            method: "native".into(),
            provider_version: "1".into(),
            generation_digest: "digest".into(),
            auth_contract_fingerprint: "contract".into(),
            identity,
        },
    };
    let share = Mutation {
        expected_revision: 1,
        change: Change::CreateBrowserShare {
            label: "fixture".into(),
        },
    };
    let writers = || -> Vec<(&str, BoxFuture<'_, ()>)> {
        vec![
            (
                "grant",
                store
                    .prepare_provider_grant(OWNER, "grant", &grant)
                    .map(drop)
                    .boxed(),
            ),
            (
                "binding",
                store
                    .bind_native_login_identity(OWNER, "none", &completion, 1)
                    .map(drop)
                    .boxed(),
            ),
            (
                "share",
                store
                    .mutate_browser_shares(OWNER, "share", &share)
                    .map(drop)
                    .boxed(),
            ),
            (
                "reset",
                store
                    .finish_share_reset(OWNER, ("none", "none"), true)
                    .map(drop)
                    .boxed(),
            ),
            (
                "endpoint",
                store
                    .ensure_custom_endpoint_account(OWNER, "fixture", "fixture", None)
                    .map(drop)
                    .boxed(),
            ),
        ]
    };
    let action = || async {
        for (name, writer) in writers() {
            let early = tokio::time::timeout(Duration::from_millis(100), writer).await;
            assert!(early.is_err(), "{name} did not wait");
        }
        Ok(())
    };
    let run = store.with_account_of_moved_session(it.of(), |_| true, action);
    run.await.unwrap();
    for (name, writer) in writers() {
        let after = tokio::time::timeout(Duration::from_secs(5), writer).await;
        assert!(after.is_ok(), "{name} still waits");
    }
}

/// Such as one that a command opens beside the other in the same process.
#[tokio::test]
async fn a_change_through_another_store_of_the_database_waits_as_well() {
    let it = Moved::new().await;
    let url = format!("sqlite://{}", it.root.path().join("db.sqlite3").display());
    let artifacts = it.root.path().join("artifacts");
    let second = Store::connect(&url, artifacts).await.unwrap();
    let off = Change::SetEnabled {
        id: it.account.clone(),
        enabled: false,
    };
    let mut off = Box::pin(mutate(&second, "off", 1, off));
    let early = &mut off;
    let action = move || async move {
        let waits = tokio::time::timeout(Duration::from_millis(200), early).await;
        assert!(waits.is_err(), "it was turned off during the write");
        Ok(())
    };
    let run = (it.store).with_account_of_moved_session(it.of(), |_| true, action);
    run.await.unwrap();
    off.await;
    assert_eq!(it.refused(it.of()).await, "account_unavailable");
}
