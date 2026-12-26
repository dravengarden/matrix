//! A subscription sign-in binds the account identity under the owner lock.
use super::*;
use crate::store::provider_accounts::{
    Change, Mutation, MutationResult,
    logins::{DispatchRejection, DispatchScope, NativeCompletion, Request},
};
use crate::{
    account_controls::AccountState,
    store::account_controls::{StateChange, test_home},
};

pub(super) const OWNER: &str = "0123456789abcdef0123456789abcdef";
pub(super) const MACHINE: &str = "ovh";

pub(super) async fn store(root: &std::path::Path) -> Store {
    let url = format!("sqlite://{}", root.join("db.sqlite3").display());
    let store = Store::connect(&url, root.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
        .insert_user(&crate::store::ProductUser {
            id: OWNER.into(),
            username: "owner".into(),
            password_algo: "fixture".into(),
            password_hash: "fixture".into(),
            created_at_ms: 0,
            updated_at_ms: 0,
            disabled_at_ms: None,
        })
        .await
        .unwrap();
    let key = {
        use base64::Engine as _;
        let public = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([8; 32]));
        base64::engine::general_purpose::STANDARD.encode(public.as_bytes())
    };
    let token = store
        .create_machine_enrollment("ovh", "ovh", 60)
        .await
        .unwrap();
    store
        .consume_machine_enrollment(&token, &format!("ssh-ed25519 {key}"), &key)
        .await
        .unwrap();
    store
}

pub(super) async fn create(store: &Store, revision: i64, label: &str) -> ProviderAccountId {
    let input = Mutation {
        expected_revision: revision,
        change: Change::Create {
            provider_id: "codex".into(),
            label: label.into(),
        },
    };
    match store
        .mutate_provider_accounts(OWNER, label, &input)
        .await
        .unwrap()
    {
        MutationResult::Applied(receipt) => receipt.account_id,
        other => panic!("{other:?}"),
    }
}

fn identity(subject: &str) -> crate::provider_account::NativeIdentity {
    crate::provider_account::NativeIdentity {
        authority: "chatgpt".into(),
        subject: subject.into(),
        tenant: Some("org".into()),
    }
}

async fn sign_in(
    store: &Store,
    account: &ProviderAccountId,
    who: &crate::provider_account::NativeIdentity,
) -> Result<bool> {
    let mut ran = false;
    store
        .with_portable_account(
            OWNER,
            account,
            Use::SignIn(who),
            PortableCall::Other,
            |_| true,
            || {
                ran = true;
                async { Ok(()) }
            },
        )
        .await?;
    Ok(ran)
}

#[tokio::test]
async fn the_first_sign_in_binds_the_identity_and_a_different_one_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path()).await;
    let lark = create(&store, 0, "Lark").await;
    let pika = create(&store, 1, "Pika").await;
    assert!(sign_in(&store, &lark, &identity("lark")).await.unwrap());
    let registry = store.provider_accounts(OWNER).await.unwrap();
    let account = registry.accounts.iter().find(|a| a.id == lark).unwrap();
    assert!(account.portable_credentials && account.identity_fingerprint.is_some());
    assert_eq!(registry.revision, 3);
    // Signing in again as the same identity changes nothing visible.
    assert!(sign_in(&store, &lark, &identity("lark")).await.unwrap());
    assert_eq!(store.provider_accounts(OWNER).await.unwrap().revision, 3);
    // Another identity never enters this account, nor this one another card.
    let error = sign_in(&store, &lark, &identity("fox")).await.unwrap_err();
    assert_eq!(error.to_string(), "native_identity_mismatch");
    let error = sign_in(&store, &pika, &identity("lark")).await.unwrap_err();
    assert_eq!(error.to_string(), "native_identity_already_bound");
    assert_eq!(
        store
            .provider_account_owner(&lark)
            .await
            .unwrap()
            .as_deref(),
        Some(OWNER)
    );
    let unknown: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    assert_eq!(store.provider_account_owner(&unknown).await.unwrap(), None);
}

#[tokio::test]
async fn vault_generations_start_above_native_ones() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path()).await;
    let lark = create(&store, 0, "Pika").await;
    assert_eq!(
        store.native_generation_floor(OWNER, &lark).await.unwrap(),
        0
    );
    for (index, machine) in ["ovh", "ovh", "hawk"].into_iter().enumerate() {
        store
            .claim_native_provider_login(
                OWNER,
                &format!("login-{index}"),
                &crate::store::provider_accounts::logins::Request {
                    account_id: lark.clone(),
                    machine_id: machine.into(),
                    provider_version: "1".into(),
                    generation_digest: "digest".into(),
                    method: "chatgpt-subscription".into(),
                },
            )
            .await
            .unwrap();
    }
    assert_eq!(
        store.native_generation_floor(OWNER, &lark).await.unwrap(),
        2
    );
    // A new Codex sign-in is a vault candidate: it reserves no native profile.
    let claim = store
        .claim_provider_login(
            OWNER,
            "login-vault",
            &crate::store::provider_accounts::logins::Request {
                account_id: lark.clone(),
                machine_id: "ovh".into(),
                provider_version: "1".into(),
                generation_digest: "digest".into(),
                method: "chatgpt-subscription".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(claim.receipt.native_generation, None);
}

#[tokio::test]
async fn claude_sign_ins_stay_native_per_machine() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path()).await;
    let input = Mutation {
        expected_revision: 0,
        change: Change::Create {
            provider_id: "claude-code".into(),
            label: "Lark".into(),
        },
    };
    let MutationResult::Applied(created) = store
        .mutate_provider_accounts(OWNER, "create", &input)
        .await
        .unwrap()
    else {
        panic!("create");
    };
    let claim = store
        .claim_provider_login(
            OWNER,
            "login-claude",
            &crate::store::provider_accounts::logins::Request {
                account_id: created.account_id,
                machine_id: "ovh".into(),
                provider_version: "1".into(),
                generation_digest: "digest".into(),
                method: "claude-subscription".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(claim.receipt.native_generation, Some(1));
}

/// A dispatched Codex login of `account` on the enrolled `ovh`.
async fn dispatched(store: &Store, account: &ProviderAccountId, operation: &str) -> String {
    let claim = store
        .claim_provider_login(
            OWNER,
            operation,
            &crate::store::provider_accounts::logins::Request {
                account_id: account.clone(),
                machine_id: "ovh".into(),
                provider_version: "1".into(),
                generation_digest: "digest".into(),
                method: "chatgpt-subscription".into(),
            },
        )
        .await
        .unwrap();
    let key = {
        use base64::Engine as _;
        let public = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([8; 32]));
        base64::engine::general_purpose::STANDARD.encode(public.as_bytes())
    };
    let scope = crate::store::provider_accounts::logins::DispatchScope {
        registry_revision: store.provider_accounts(OWNER).await.unwrap().revision,
        recipient_fingerprint: crate::digest::hex_sha256(key.as_bytes()),
    };
    store
        .with_provider_login_dispatch(OWNER, operation, &claim, &scope, || Ok(()))
        .await
        .unwrap();
    claim.receipt.request_id
}

async fn commit(
    store: &Store,
    account: &ProviderAccountId,
    request: &str,
    who: &crate::provider_account::NativeIdentity,
    admitted: bool,
    write: Result<u64>,
) -> Result<()> {
    store
        .commit_subscription_sign_in(
            OWNER,
            account,
            who,
            SignInLogin {
                request_id: request,
                machine_id: "ovh",
            },
            || {
                ensure!(admitted, "authentication_request_expired");
                Ok(())
            },
            |_floor| write.map(|generation| ((), generation)),
        )
        .await
}

#[tokio::test]
async fn a_sign_in_binds_and_commits_only_for_its_admitted_live_request() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path()).await;
    let pika = create(&store, 0, "Pika").await;
    let request = dispatched(&store, &pika, "login-1").await;
    let bound = |store: &Store| {
        let (store, pika) = (store.clone(), pika.clone());
        async move {
            let registry = store.provider_accounts(OWNER).await.unwrap();
            let account = registry
                .accounts
                .into_iter()
                .find(|a| a.id == pika)
                .unwrap();
            (
                account.identity_fingerprint.is_some(),
                account.portable_credentials,
            )
        }
    };
    // An expired candidate binds nothing.
    let error = commit(&store, &pika, &request, &identity("pika"), false, Ok(1)).await;
    assert_eq!(
        error.unwrap_err().to_string(),
        "authentication_request_expired"
    );
    assert_eq!(bound(&store).await, (false, false));
    // A failing vault write leaves the binding and revocation mark durable.
    assert!(
        commit(
            &store,
            &pika,
            &request,
            &identity("pika"),
            true,
            Err(anyhow::anyhow!("x"))
        )
        .await
        .is_err()
    );
    assert_eq!(bound(&store).await, (true, true));
    // The committed generation is durable completion evidence.
    commit(&store, &pika, &request, &identity("pika"), true, Ok(7))
        .await
        .unwrap();
    let receipt = store
        .provider_login_receipt(OWNER, "login-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipt.vault_generation, Some(7));
    // Named usage binds to the latest explicit sign-in, not to refreshes.
    assert_eq!(
        store.latest_vault_sign_in(OWNER, &pika).await.unwrap(),
        Some(7)
    );
    assert_eq!(
        store
            .latest_vault_sign_in("someone-else", &pika)
            .await
            .unwrap(),
        None
    );
    // Disabling and re-enabling the account fences the old login.
    let fenced = create(
        &store,
        store.provider_accounts(OWNER).await.unwrap().revision,
        "Fox",
    )
    .await;
    let old = dispatched(&store, &fenced, "login-2").await;
    for (index, enabled) in [false, true].into_iter().enumerate() {
        let revision = store.provider_accounts(OWNER).await.unwrap().revision;
        let input = Mutation {
            expected_revision: revision,
            change: Change::SetEnabled {
                id: fenced.clone(),
                enabled,
            },
        };
        store
            .mutate_provider_accounts(OWNER, &format!("toggle-{index}"), &input)
            .await
            .unwrap();
    }
    let error = commit(&store, &fenced, &old, &identity("fox"), true, Ok(1)).await;
    assert_eq!(
        error.unwrap_err().to_string(),
        "login_admission_revision_changed"
    );
    // A cancelled login never commits.
    let cancelled = dispatched(&store, &fenced, "login-3").await;
    store.cancel_provider_login(OWNER, "login-3").await.unwrap();
    let error = commit(&store, &fenced, &cancelled, &identity("fox"), true, Ok(1)).await;
    assert_eq!(
        error.unwrap_err().to_string(),
        "authentication_request_unavailable"
    );
    let registry = store.provider_accounts(OWNER).await.unwrap();
    let fox = registry.accounts.iter().find(|a| a.id == fenced).unwrap();
    assert!(fox.identity_fingerprint.is_none());
}

fn login_request(account: &ProviderAccountId, machine: &str, method: &str) -> Request {
    Request {
        account_id: account.clone(),
        machine_id: machine.into(),
        provider_version: "1".into(),
        generation_digest: "digest".into(),
        method: method.into(),
    }
}

/// An account that signed in on one Machine, whose sign-in may be promoted.
async fn native_login(store: &Store) -> (ProviderAccountId, NativeCompletion, DispatchScope) {
    let MutationResult::Applied(created) = store
        .mutate_provider_accounts(
            OWNER,
            "create-agy",
            &Mutation {
                expected_revision: 0,
                change: Change::Create {
                    provider_id: "antigravity".into(),
                    label: "Fixture".into(),
                },
            },
        )
        .await
        .unwrap()
    else {
        panic!("create")
    };
    let account = created.account_id;
    let native = store
        .claim_native_provider_login(
            OWNER,
            "native-ovh",
            &login_request(&account, MACHINE, "google-subscription"),
        )
        .await
        .unwrap();
    for index in 0..3 {
        store
            .claim_native_provider_login(
                OWNER,
                &format!("native-other-{index}"),
                &login_request(&account, "other", "google-subscription"),
            )
            .await
            .unwrap();
    }
    let public = store
        .machine_encryption_public_key(MACHINE)
        .await
        .unwrap()
        .unwrap();
    let recipient_fingerprint = crate::digest::hex_sha256(public.as_bytes());
    let scope = DispatchScope {
        registry_revision: created.registry.revision,
        recipient_fingerprint: recipient_fingerprint.clone(),
    };
    store
        .with_provider_login_dispatch(OWNER, "native-ovh", &native, &scope, || Ok(()))
        .await
        .unwrap();
    let source = NativeCompletion {
        machine_id: MACHINE.into(),
        recipient_fingerprint,
        profile: crate::provider_account::NativeProfileReceipt {
            account_id: account.clone(),
            provider_id: "antigravity".into(),
            request_id: native.receipt.request_id,
            generation: 1,
            provider_version: "1".into(),
            generation_digest: "digest".into(),
            method: "google-subscription".into(),
            auth_contract_fingerprint: "contract".into(),
            identity: crate::provider_account::NativeIdentity {
                authority: "google".into(),
                subject: account.as_str().to_owned(),
                tenant: None,
            },
        },
    };
    store
        .record_native_login_completion(OWNER, "native-ovh", &source)
        .await
        .unwrap();
    store
        .bind_native_login_identity(OWNER, "native-ovh", &source, created.registry.revision)
        .await
        .unwrap();
    (account, source, scope)
}

#[tokio::test]
async fn antigravity_native_promotion_keeps_source_and_commits_once_above_all_native_generations() {
    promotes_once(false).await;
}

/// The same once the holds are in the Home ledger.
#[tokio::test]
async fn a_promotion_asks_the_ledger_for_the_hold() {
    promotes_once(true).await;
}

#[allow(clippy::too_many_lines)] // One durable native-to-vault lifecycle fixture.
async fn promotes_once(moved: bool) {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path()).await;
    let _ledger = if moved {
        let ledger = test_home::open(root.path());
        test_home::move_out(&store, &ledger, root.path())
            .await
            .unwrap();
        Some(ledger)
    } else {
        None
    };
    let (account, source, scope) = native_login(&store).await;
    let old = store
        .provider_login_receipt(OWNER, "native-ovh")
        .await
        .unwrap()
        .unwrap();

    let request = login_request(&account, "ovh", "google-account");
    let claim = store
        .claim_native_promotion(OWNER, "promote", &request)
        .await
        .unwrap();
    assert!(claim.fresh && claim.receipt.native_generation.is_none());
    let scope = DispatchScope {
        registry_revision: store.provider_accounts(OWNER).await.unwrap().revision,
        ..scope
    };
    store
        .with_provider_login_dispatch(OWNER, "promote", &claim, &scope, || Ok(()))
        .await
        .unwrap();

    // A stale source must fail before the revocation marker, even though
    // the synthetic login itself was freshly dispatched.
    let mut stale = source.clone();
    stale.profile.generation = 999;
    let refused = store
        .claim_native_promotion(OWNER, "refused-promotion", &request)
        .await
        .unwrap();
    store
        .with_provider_login_dispatch(OWNER, "refused-promotion", &refused, &scope, || Ok(()))
        .await
        .unwrap();
    let err = store
        .commit_native_promotion::<()>(
            OWNER,
            &account,
            (
                SignInLogin {
                    request_id: &refused.receipt.request_id,
                    machine_id: "ovh",
                },
                &stale,
            ),
            || panic!("unadmitted source reached the precheck"),
            |_| panic!("unadmitted source reached the vault"),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("native_promotion_profile_changed"));
    let registry = store.provider_accounts(OWNER).await.unwrap();
    assert!(
        !registry
            .accounts
            .iter()
            .find(|a| a.id == account)
            .unwrap()
            .portable_credentials
    );
    let refusal = store
        .reject_provider_login(
            OWNER,
            "refused-promotion",
            &refused,
            DispatchRejection::StartRejected,
        )
        .await
        .unwrap();
    let replay = store
        .claim_native_promotion(OWNER, "refused-promotion", &request)
        .await
        .unwrap();
    assert!(!replay.fresh);
    assert_eq!(replay.receipt, refusal);
    assert!(refusal.vault_generation.is_none());

    let package: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(include_str!(
        "../../../../../../plugins/antigravity/provider.json"
    ))
    .unwrap();
    let package = cowboy_provider_sdk::build_package(package.compile().unwrap()).unwrap();
    let vault = crate::provider_service::ProviderAuthService::open(root.path()).unwrap();
    let vault = vault.account(&account).unwrap();
    let bundle = crate::machine_protocol::PortableCredentialBundle {
        portable_schema: "antigravity-auth-v1".into(),
        method_id: "google-account".into(),
        values: std::collections::BTreeMap::from([("oauth_token".into(), "c3ludGhldGlj".into())]),
    };
    let login = SignInLogin {
        request_id: &claim.receipt.request_id,
        machine_id: "ovh",
    };
    store
        .commit_native_promotion(
            OWNER,
            &account,
            (login, &source),
            || Ok(()),
            |floor| {
                assert_eq!(floor, 3);
                vault.commit_account(
                    std::slice::from_ref(&package),
                    &bundle,
                    "antigravity",
                    floor,
                )?;
                Ok(((), vault.status("antigravity").unwrap().auth_generation))
            },
        )
        .await
        .unwrap();
    assert_eq!(
        store.latest_vault_sign_in(OWNER, &account).await.unwrap(),
        Some(4)
    );
    assert_eq!(
        store.first_vault_sign_in(OWNER, &account).await.unwrap(),
        Some(4)
    );
    assert_eq!(
        store
            .provider_login_receipt(OWNER, "native-ovh")
            .await
            .unwrap()
            .unwrap(),
        old
    );
    assert_eq!(
        store
            .native_login_for_session(OWNER, &account, "ovh")
            .await
            .unwrap()
            .unwrap()
            .1,
        source
    );
    assert!(
        !store
            .claim_native_promotion(OWNER, "promote", &request)
            .await
            .unwrap()
            .fresh
    );
    assert!(
        store
            .commit_native_promotion(
                OWNER,
                &account,
                (login, &source),
                || Ok(()),
                |_| -> Result<((), u64)> { panic!("replayed vault write") }
            )
            .await
            .is_err()
    );
    assert_eq!(vault.status("antigravity").unwrap().auth_generation, 4);
    // A different owner cannot see or use this account or promotion.
    assert!(
        store
            .provider_login_receipt("other-owner", "promote")
            .await
            .unwrap()
            .is_none()
    );
    let registry = store.provider_accounts(OWNER).await.unwrap();
    let MutationResult::Applied(revoking) = store
        .mutate_provider_accounts(
            OWNER,
            "revoke-fixture",
            &Mutation {
                expected_revision: registry.revision,
                change: Change::BeginRevocation {
                    id: account.clone(),
                },
            },
        )
        .await
        .unwrap()
    else {
        panic!("revoke fixture")
    };
    let plan = revoking.revocation.unwrap();
    assert!(plan.portable_credentials);
    assert!(
        plan.logins
            .iter()
            .any(|target| target.operation_id == "native-ovh")
    );
    assert!(
        !plan
            .logins
            .iter()
            .any(|target| target.operation_id == "promote")
    );
}

#[tokio::test]
async fn portable_observation_rechecks_antigravity_kill_switch_under_owner_lock() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path()).await;
    let MutationResult::Applied(created) = store
        .mutate_provider_accounts(
            OWNER,
            "create-observe",
            &Mutation {
                expected_revision: 0,
                change: Change::Create {
                    provider_id: "antigravity".into(),
                    label: "Fixture".into(),
                },
            },
        )
        .await
        .unwrap()
    else {
        panic!("create")
    };
    let id = created.account_id;
    let observe = || {
        store.with_portable_account(
            OWNER,
            &id,
            Use::Observe,
            PortableCall::Other,
            |_| true,
            || async { Ok(7) },
        )
    };
    assert_eq!(observe().await.unwrap(), 7);
    let state = |state, revision| StateChange {
        account_id: id.as_str(),
        owner_user_id: OWNER,
        provider_id: "antigravity",
        state,
        reason: "fixture",
        until_ms: None,
        expected_revision: Some(revision),
        fence: None,
        now_ms: 1,
    };
    store
        .set_account_state(&state(AccountState::Blocked, 0))
        .await
        .unwrap()
        .unwrap();
    let refused = store
        .with_portable_account::<(), _>(
            OWNER,
            &id,
            Use::Observe,
            PortableCall::Other,
            |_| true,
            || async { panic!("blocked observation reached dispatch") },
        )
        .await
        .unwrap_err();
    assert_eq!(refused.to_string(), "antigravity_account_blocked");
    store
        .set_account_state(&state(AccountState::Ok, 1))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(observe().await.unwrap(), 7);
}

async fn block(store: &Store, account: &ProviderAccountId, state: AccountState) {
    let change = StateChange {
        account_id: account.as_str(),
        owner_user_id: OWNER,
        provider_id: "antigravity",
        state,
        reason: "fixture",
        until_ms: None,
        expected_revision: None,
        fence: None,
        now_ms: 1,
    };
    store.set_account_state(&change).await.unwrap().unwrap();
}

/// A block after the move refuses a promotion at both of its steps, and so does a lost
/// ledger. A block that arrives after the decision waits for the commit.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_block_lands_between_the_decision_and_the_commit_of_a_promotion() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path()).await;
    let (account, source, scope) = native_login(&store).await;
    let ledger = test_home::open(root.path());
    test_home::move_out(&store, &ledger, root.path())
        .await
        .unwrap();
    let request = login_request(&account, MACHINE, "google-account");
    let claim = store
        .claim_native_promotion(OWNER, "promote", &request)
        .await
        .unwrap();
    let scope = DispatchScope {
        registry_revision: store.provider_accounts(OWNER).await.unwrap().revision,
        ..scope
    };
    store
        .with_provider_login_dispatch(OWNER, "promote", &claim, &scope, || Ok(()))
        .await
        .unwrap();
    let login = SignInLogin {
        request_id: &claim.receipt.request_id,
        machine_id: MACHINE,
    };
    // Whoever blocks the account while a step runs. It may not be stored before the end.
    let blocks_meanwhile = || {
        let (other, account) = (store.clone(), account.clone());
        let blocked = tokio::spawn(async move {
            block(&other, &account, AccountState::Blocked).await;
        });
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(20);
        // It waits once nobody else can begin to decide.
        while store.moved.hold_changes.try_read().is_ok() {
            assert!(!blocked.is_finished(), "blocked before the commit");
            assert!(std::time::Instant::now() < limit, "nobody waits");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        blocked
    };

    block(&store, &account, AccountState::Blocked).await;
    let refused = store.commit_native_promotion::<()>(
        OWNER,
        &account,
        (login, &source),
        || panic!("a blocked account reached the precheck"),
        |_| panic!("a blocked account reached the vault"),
    );
    let refused = refused.await.unwrap_err().to_string();
    assert_eq!(refused, "antigravity_account_blocked");

    // The account is free, and a process that does not find the ledger cannot know.
    block(&store, &account, AccountState::Ok).await;
    let url = format!("sqlite://{}", root.path().join("db.sqlite3").display());
    let lost = Store::connect(&url, root.path().join("artifacts"));
    let lost = lost.await.unwrap();
    let elsewhere = root.path().join("elsewhere");
    lost.locate_holds(Some(elsewhere)).await.unwrap();
    let refused = lost.commit_native_promotion::<()>(
        OWNER,
        &account,
        (login, &source),
        || panic!("an unknown hold reached the precheck"),
        |_| panic!("an unknown hold reached the vault"),
    );
    assert_eq!(refused.await.unwrap_err().to_string(), "unavailable");

    // Blocked during the first step, which commits. The second one asks again.
    let mut blocked = None;
    let refused = store.commit_native_promotion::<()>(
        OWNER,
        &account,
        (login, &source),
        || {
            blocked = Some(blocks_meanwhile());
            Ok(())
        },
        |_| panic!("a blocked account reached the vault"),
    );
    let refused = refused.await.unwrap_err().to_string();
    assert_eq!(refused, "antigravity_account_blocked");
    blocked.unwrap().await.unwrap();

    // Blocked during the second one: it commits, and then the block is there.
    block(&store, &account, AccountState::Ok).await;
    let mut blocked = None;
    let committed = store.commit_native_promotion(
        OWNER,
        &account,
        (login, &source),
        || Ok(()),
        |floor| {
            blocked = Some(blocks_meanwhile());
            Ok(((), floor + 1))
        },
    );
    committed.await.unwrap();
    blocked.unwrap().await.unwrap();
    let hold = store.account_control(account.as_str()).await.unwrap();
    assert_eq!(hold.unwrap().state, AccountState::Blocked);
}
