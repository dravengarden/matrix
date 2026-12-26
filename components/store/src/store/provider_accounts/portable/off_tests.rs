//! What a turn still reports is admitted for its own session, and only while the account
//! is off.
use super::sign_in_tests::{MACHINE, OWNER, create, store};
use super::*;
use crate::model::SessionMeta;
use crate::store::provider_accounts::{Change, Mutation};

async fn admits(store: &Store, usage: Use<'_>, account: &ProviderAccountId) -> bool {
    let mut ran = false;
    let act = || {
        ran = true;
        async { Ok(()) }
    };
    let call = PortableCall::EventProjection;
    let done = store.with_portable_account(OWNER, account, usage, call, |_| true, act);
    assert_eq!(done.await.is_ok(), ran);
    ran
}

async fn change(store: &Store, change: Change) {
    let expected_revision = store.provider_accounts(OWNER).await.unwrap().revision;
    let input = Mutation {
        expected_revision,
        change,
    };
    let operation = format!("change-{expected_revision}");
    let done = store.mutate_provider_accounts(OWNER, &operation, &input);
    done.await.unwrap();
}

#[tokio::test]
async fn only_the_bound_session_of_an_account_that_is_off_is_admitted() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path()).await;
    let account = create(&store, 0, "Lark").await;
    let other = create(&store, 1, "Pika").await;
    let mut meta = crate::store::fixtures::session("bound");
    meta.owner_user_id = Some(OWNER.into());
    meta.machine_id = MACHINE.into();
    meta.provider = "codex".into();
    meta.provider_version = "1.0.0".into();
    meta.provider_generation_digest = "sha256:fixture".into();
    meta.provider_account_id = account.clone();
    meta.provider_auth_generation = Some(1);
    store.insert_session(&meta).await.unwrap();
    let id = account.clone();

    assert!(admits(&store, Use::Existing(&meta), &account).await);
    assert!(!admits(&store, Use::Off(&meta), &account).await);
    let off = Change::SetEnabled {
        id: id.clone(),
        enabled: false,
    };
    change(&store, off).await;
    assert!(!admits(&store, Use::Existing(&meta), &account).await);
    assert!(admits(&store, Use::Off(&meta), &account).await);
    let strangers: [fn(&mut SessionMeta); 4] = [
        |meta| meta.id = "another".into(),
        |meta| meta.machine_id = "another".into(),
        |meta| meta.provider_version = "2.0.0".into(),
        |meta| meta.provider_auth_generation = Some(2),
    ];
    for stranger in strangers {
        let mut meta = meta.clone();
        stranger(&mut meta);
        assert!(!admits(&store, Use::Off(&meta), &account).await, "{meta:?}");
    }
    assert!(!admits(&store, Use::Off(&meta), &other).await);

    let on = Change::SetEnabled {
        id: id.clone(),
        enabled: true,
    };
    change(&store, on).await;
    assert!(!admits(&store, Use::Off(&meta), &account).await);
    change(&store, Change::BeginRevocation { id }).await;
    assert!(!admits(&store, Use::Existing(&meta), &account).await);
    assert!(admits(&store, Use::Off(&meta), &account).await);
}
