//! The recorded sign-in of one named Claude account on one Machine, written
//! through the store calls a real login uses. It holds no credential.

use std::path::Path;

use base64::Engine as _;

use crate::provider_account::{NativeIdentity, NativeProfileReceipt, ProviderAccountId};
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::store::Store;
use crate::store::provider_accounts::logins::{DispatchScope, NativeCompletion, Request};
use crate::store::provider_accounts::{Change, Mutation, MutationResult};

/// The one Machine these tests know.
pub(super) const MACHINE: &str = "hawk";

const LOGIN: &str = "claude-safety-login";
const LOGIN_AGAIN: &str = "claude-safety-login-again";
const LOGIN_TO_CODEX: &str = "codex-safety-login";
const LOGIN_TO_ANTIGRAVITY: &str = "antigravity-safety-login";

/// The Provider, how one signs in, and who knows the identity.
type Kind = (&'static str, &'static str, &'static str);
const CLAUDE: Kind = ("claude-code", "claude-subscription", "claude-ai");
const CODEX: Kind = ("codex", "chatgpt-subscription", "chatgpt");
const ANTIGRAVITY: Kind = ("antigravity", "google-account", "google");

/// The version, digest and login contract that a Provider had at the sign-in.
type Release = (String, String, String);

/// One that no catalog has.
fn unknown_release() -> Release {
    let digest = |letter: &str| format!("sha256:{}", letter.repeat(64));
    ("1.0.0".into(), digest("a"), digest("c"))
}

pub(super) async fn sign_in(store: &Store, directory: &Path) {
    enroll_and_sign_in(store, directory, CLAUDE, unknown_release()).await;
}

/// The same to an installed release of either Provider.
pub(super) async fn sign_in_to(
    store: &Store,
    directory: &Path,
    provider: &str,
    release: Release,
) -> ProviderAccountId {
    let kind = [CLAUDE, CODEX]
        .into_iter()
        .find(|kind| kind.0 == provider)
        .unwrap();
    enroll_and_sign_in(store, directory, kind, release).await
}

async fn enroll_and_sign_in(
    store: &Store,
    directory: &Path,
    kind: Kind,
    release: Release,
) -> ProviderAccountId {
    let key = crate::machine_auth::MachineIdentity::load_or_create(directory).unwrap();
    let recipient = base64::engine::general_purpose::STANDARD.encode([9_u8; 32]);
    let token = store
        .create_machine_enrollment(MACHINE, "Fake", 60)
        .await
        .unwrap();
    store
        .consume_machine_enrollment(&token, key.public_key(), &recipient)
        .await
        .unwrap();
    let account = create(store, kind.0, 0).await;
    let login = begin(store, (LOGIN, kind), release, account.clone(), &recipient).await;
    finish(store, login).await;
    account
}

/// The same for an account of Codex, once this Machine has the one of Claude.
pub(super) async fn sign_in_to_codex(store: &Store) -> NativeProfileReceipt {
    sign_in_beside(store, (LOGIN_TO_CODEX, CODEX)).await
}

/// The same for one of Antigravity, which the Service has yet to admit.
pub(super) async fn sign_in_to_antigravity(store: &Store) -> NativeProfileReceipt {
    sign_in_beside(store, (LOGIN_TO_ANTIGRAVITY, ANTIGRAVITY)).await
}

async fn sign_in_beside(store: &Store, login: (&'static str, Kind)) -> NativeProfileReceipt {
    let revision = store.provider_accounts(OWNER_ID).await.unwrap().revision;
    let account = create(store, login.1.0, revision).await;
    let recipient = store.machine_encryption_public_key(MACHINE).await.unwrap();
    let recipient = recipient.unwrap();
    let login = begin(store, login, unknown_release(), account, &recipient).await;
    let profile = login.completion.profile.clone();
    finish(store, login).await;
    profile
}

async fn create(store: &Store, provider: &str, expected_revision: i64) -> ProviderAccountId {
    let account = Mutation {
        expected_revision,
        change: Change::Create {
            provider_id: provider.into(),
            label: "Fixture".into(),
        },
    };
    let MutationResult::Applied(created) = store
        .mutate_provider_accounts(OWNER_ID, &format!("{provider}-safety-account"), &account)
        .await
        .unwrap()
    else {
        panic!("the account was not created");
    };
    created.account_id.clone()
}

/// The owner signs in to the same account again: a new credential generation.
pub(super) async fn sign_in_again(store: &Store) {
    let login = begin_again(store).await;
    finish(store, login).await;
}

/// The same until the Machine has signed in. Its identity is not verified yet,
/// and until it is, nothing of the account is sent.
pub(super) async fn begin_again(store: &Store) -> Started {
    let account = profile(store).await.account_id;
    let recipient = store.machine_encryption_public_key(MACHINE).await.unwrap();
    begin(
        store,
        (LOGIN_AGAIN, CLAUDE),
        unknown_release(),
        account,
        &recipient.unwrap(),
    )
    .await
}

/// A sign-in whose identity is still to be verified.
pub(super) struct Started {
    login: &'static str,
    registry_revision: i64,
    completion: NativeCompletion,
}

async fn begin(
    store: &Store,
    (login, (provider, method, authority)): (&'static str, Kind),
    (provider_version, generation_digest, contract): Release,
    account_id: ProviderAccountId,
    recipient: &str,
) -> Started {
    let request = Request {
        account_id,
        machine_id: MACHINE.into(),
        provider_version,
        generation_digest,
        method: method.into(),
    };
    let claim = store
        .claim_native_provider_login(OWNER_ID, login, &request)
        .await
        .unwrap();
    let scope = DispatchScope {
        registry_revision: store.provider_accounts(OWNER_ID).await.unwrap().revision,
        recipient_fingerprint: crate::digest::hex_sha256(recipient.as_bytes()),
    };
    store
        .with_provider_login_dispatch(OWNER_ID, login, &claim, &scope, || Ok(()))
        .await
        .unwrap();
    let completion = NativeCompletion {
        machine_id: request.machine_id,
        recipient_fingerprint: scope.recipient_fingerprint,
        profile: NativeProfileReceipt {
            account_id: request.account_id,
            provider_id: provider.into(),
            request_id: claim.receipt.request_id,
            generation: claim.receipt.native_generation.unwrap(),
            method: request.method,
            provider_version: request.provider_version,
            generation_digest: request.generation_digest,
            auth_contract_fingerprint: contract,
            identity: NativeIdentity {
                authority: authority.into(),
                subject: "fixture".into(),
                tenant: Some("fixture".into()),
            },
        },
    };
    store
        .record_native_login_completion(OWNER_ID, login, &completion)
        .await
        .unwrap();
    Started {
        login,
        registry_revision: scope.registry_revision,
        completion,
    }
}

pub(super) async fn finish(store: &Store, started: Started) {
    let Started {
        login,
        registry_revision,
        completion,
    } = started;
    store
        .bind_native_login_identity(OWNER_ID, login, &completion, registry_revision)
        .await
        .unwrap();
}

/// What a session on that account is pinned to.
pub(super) async fn profile(store: &Store) -> NativeProfileReceipt {
    let receipt = store
        .provider_login_receipt(OWNER_ID, LOGIN)
        .await
        .unwrap()
        .unwrap();
    receipt.native_completion.unwrap().profile
}
