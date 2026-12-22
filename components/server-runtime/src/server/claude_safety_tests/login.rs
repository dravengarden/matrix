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
const METHOD: &str = "claude-subscription";

pub(super) async fn sign_in(store: &Store, directory: &Path) {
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
    let account = Mutation {
        expected_revision: 0,
        change: Change::Create {
            provider_id: "claude-code".into(),
            label: "Fixture".into(),
        },
    };
    let MutationResult::Applied(created) = store
        .mutate_provider_accounts(OWNER_ID, "claude-safety-account", &account)
        .await
        .unwrap()
    else {
        panic!("the account was not created");
    };
    complete(store, LOGIN, created.account_id.clone(), &recipient).await;
}

/// The owner signs in to the same account again: a new credential generation.
pub(super) async fn sign_in_again(store: &Store) {
    let account = profile(store).await.account_id;
    let recipient = store.machine_encryption_public_key(MACHINE).await.unwrap();
    complete(store, LOGIN_AGAIN, account, &recipient.unwrap()).await;
}

async fn complete(store: &Store, login: &str, account_id: ProviderAccountId, recipient: &str) {
    let request = Request {
        account_id,
        machine_id: MACHINE.into(),
        provider_version: "1.0.0".into(),
        generation_digest: format!("sha256:{}", "a".repeat(64)),
        method: METHOD.into(),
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
            provider_id: "claude-code".into(),
            request_id: claim.receipt.request_id,
            generation: claim.receipt.native_generation.unwrap(),
            method: request.method,
            provider_version: request.provider_version,
            generation_digest: request.generation_digest,
            auth_contract_fingerprint: format!("sha256:{}", "c".repeat(64)),
            identity: NativeIdentity {
                authority: "claude-ai".into(),
                subject: "fixture".into(),
                tenant: Some("fixture".into()),
            },
        },
    };
    store
        .record_native_login_completion(OWNER_ID, login, &completion)
        .await
        .unwrap();
    store
        .bind_native_login_identity(OWNER_ID, login, &completion, scope.registry_revision)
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
