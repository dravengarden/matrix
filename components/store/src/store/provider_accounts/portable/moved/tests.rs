use super::super::tests::{OWNER, fixture, mutate};
use super::*;
use crate::store::provider_accounts::Change;
use std::time::Duration;

struct Moved {
    store: Store,
    account: ProviderAccountId,
    _root: tempfile::TempDir,
}

impl Moved {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (store, _) = fixture(root.path()).await;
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
            _root: root,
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
