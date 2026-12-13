//! Fixtures for tests of `agent_initiated_use` admission.
use super::*;
use crate::provider_account::ProviderAccountId;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::store::provider_accounts::{Change, Mutation, MutationResult};
use cowboy_provider_sdk::backend::{BackendMethod, CredentialKind, Custody};

/// A named `codex` API-key Account (owner-started only by default).
pub async fn deny_account(state: &AppState) -> ProviderAccountId {
    // Named accounts need the Service gate, as in production.
    let report = crate::config::check_text(
        crate::config::Scope::Service,
        "schema = 1\n[accounts]\nnative_claude_sessions = true\n",
        None,
    );
    state.service_config.reload(&report).unwrap();
    let source: cowboy_provider_sdk::StandardProviderSource =
        serde_json::from_str(include_str!("../../../../../plugins/codex/provider.json")).unwrap();
    let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
    state.provider_catalog.install_fixture_package(package);
    let db = state.store.as_ref().unwrap();
    let revision = db.provider_accounts(OWNER_ID).await.unwrap().revision;
    let MutationResult::Applied(created) = db
        .mutate_provider_accounts(
            OWNER_ID,
            &format!("seed-deny-{revision}"),
            &Mutation {
                expected_revision: revision,
                change: Change::Create {
                    provider_id: "codex".into(),
                    label: "OpenAI API".into(),
                },
            },
        )
        .await
        .unwrap()
    else {
        panic!("create refused")
    };
    db.backfill_account_metadata(
        OWNER_ID,
        &created.account_id,
        "codex",
        &BackendMethod {
            id: "api-key".into(),
            kind: CredentialKind::ApiKey,
            custody: Custody::Portable,
            credential_schema: "key-v1".into(),
            requires_host_placement_pin: false,
            service_admission_required: false,
            network_constraints: vec![],
            identity_extractor: String::new(),
        },
        "openai",
    )
    .await
    .unwrap();
    created.account_id
}

/// A session of a deny Account; returns its owner and id.
pub async fn deny_parent(state: &AppState, id: &str) -> (String, String) {
    let account = deny_account(state).await;
    state.hub.create_session(crate::core::SessionRegistration {
        id: id.into(),
        provider: "codex".into(),
        provider_version: "0.2.59".into(),
        provider_generation_digest: "sha256:test".into(),
        provider_account_id: account,
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "hawk".into(),
        workspace_id: Some("cowboy".into()),
        workspace_name: None,
        workspace_source_path: Some("/sources/cowboy".into()),
        execution_binding: None,
        cwd: "/tasks/cowboy".into(),
        title: "Parent".into(),
        origin: crate::core::SessionOrigin::Api,
        system: false,
        owner_user_id: Some(OWNER_ID.into()),
        owner_username: None,
    });
    (OWNER_ID.into(), id.into())
}
