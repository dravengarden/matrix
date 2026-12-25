//! Fixtures for tests of `agent_initiated_use` admission.
use super::*;
use crate::provider_account::ProviderAccountId;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::store::provider_accounts::agent_use::AgentInitiatedUse;
use crate::store::provider_accounts::{Change, Mutation, MutationResult};

/// A named Codex Account with an explicit, reversible owner-only policy.
pub async fn deny_account(state: &AppState) -> ProviderAccountId {
    // Named accounts need the Service gate, as in production.
    allow_named_accounts(state);
    let package = package("codex");
    let signed = provider_accounts::metadata::method(&package.manifest).unwrap();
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
    db.backfill_account_metadata(OWNER_ID, &created.account_id, "codex", &signed, "openai")
        .await
        .unwrap();
    assert!(matches!(
        db.mutate_provider_accounts(
            OWNER_ID,
            &format!("deny-policy-{revision}"),
            &Mutation {
                expected_revision: revision + 1,
                change: Change::SetAgentInitiatedUse {
                    id: created.account_id.clone(),
                    value: AgentInitiatedUse::Deny
                }
            }
        )
        .await
        .unwrap(),
        MutationResult::Applied(_)
    ));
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

/// The release of a Provider as its plugin describes it.
pub(in crate::server) fn package(provider: &str) -> cowboy_provider_sdk::ProviderPackage {
    changed_package(provider, &[])
}

/// The same with other values at these places of the description.
pub(in crate::server) fn changed_package(
    provider: &str,
    changes: &[(&str, serde_json::Value)],
) -> cowboy_provider_sdk::ProviderPackage {
    let raw = match provider {
        "claude-code" => include_str!("../../../../../plugins/claude-code/provider.json"),
        "matrix-pi-anthropic" => {
            include_str!("../../../../../plugins/matrix-pi-anthropic/provider.json")
        }
        "matrix-pi-gemini" => include_str!("../../../../../plugins/matrix-pi-gemini/provider.json"),
        "antigravity" => include_str!("../../../../../plugins/antigravity/provider.json"),
        "codex" => include_str!("../../../../../plugins/codex/provider.json"),
        _ => unreachable!(),
    };
    let mut source: serde_json::Value = serde_json::from_str(raw).unwrap();
    for (place, value) in changes {
        *source.pointer_mut(place).unwrap() = value.clone();
    }
    let source: cowboy_provider_sdk::StandardProviderSource =
        serde_json::from_value(source).unwrap();
    cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap()
}

/// The setting of the service without which no named account runs.
pub(in crate::server) fn allow_named_accounts(state: &AppState) {
    let report = crate::config::check_text(
        crate::config::Scope::Service,
        "schema = 1\n[accounts]\nnative_claude_sessions = true\n",
        None,
    );
    state.service_config.reload(&report).unwrap();
}

pub(in crate::server) async fn seed(state: &AppState, provider: &str) -> Result<(String, String)> {
    let report = crate::config::check_text(
        crate::config::Scope::Service,
        "schema = 1\n[accounts]\nnative_claude_sessions = true\n",
        None,
    );
    state.service_config.reload(&report).unwrap();
    let package = package(provider);
    state.provider_catalog.install_fixture_package(package);
    let db = store(state)?;
    let revision = db.provider_accounts(OWNER_ID).await?.revision;
    let MutationResult::Applied(created) = db
        .mutate_provider_accounts(
            OWNER_ID,
            &format!("create-{provider}"),
            &Mutation {
                expected_revision: revision,
                change: Change::Create {
                    provider_id: provider.into(),
                    label: provider.into(),
                },
            },
        )
        .await?
    else {
        anyhow::bail!("create refused")
    };
    let account = created.account_id;
    let change = Change::SetDefault {
        provider_id: provider.into(),
        id: account.clone(),
    };
    assert!(matches!(
        db.mutate_provider_accounts(
            OWNER_ID,
            &format!("default-{provider}"),
            &Mutation {
                expected_revision: revision + 1,
                change
            }
        )
        .await?,
        MutationResult::Applied(_)
    ));
    let mut folders = db.load_session_folders().await?;
    for suffix in ["one", "two"] {
        folders.push(serde_json::from_value(json!({"id":format!("{provider}-{suffix}"),"owner":OWNER_ID,"name":suffix,"position":1,"defaults":{"provider":provider}}))?);
    }
    db.replace_session_folders(Some(OWNER_ID), &folders).await?;
    state.hub.restore_session_folders(folders);
    // Seed the original migration's references before default reconciliation.
    // Conformance tests add explicit preset targets to this legacy snapshot.
    migration::translate_legacy(state, OWNER_ID, true).await?;
    state
        .hub
        .restore_session_folders(db.load_session_folders().await?);
    let agents = db.agents(OWNER_ID).await?;
    let id = agents
        .into_iter()
        .find(|(_, a)| a.definition.account_id == account.as_str())
        .context("generation failed")?
        .0;
    Ok((id, account.as_str().to_owned()))
}

pub(in crate::server) async fn identity(state: &AppState) -> Result<()> {
    let db = store(state)?;
    let method = catalog::method(&catalog::manifest(state, "codex")?)?;
    db.backfill_account_groups(OWNER_ID, |_| {
        Some(crate::store::provider_accounts::identities::Method {
            kind: method.kind,
            schema: method.credential_schema.clone(),
        })
    })
    .await?;
    db.execute_for_test("UPDATE identities SET handle='pika'")
        .await?;
    Ok(())
}

/// A generated, nondefault model head from before slug migration.
pub async fn legacy_variant(state: &AppState) -> Result<(String, String, ConfigurationPreset)> {
    let (_, account) = seed(state, "codex").await?;
    let db = store(state)?;
    identity(state).await?;
    let preset = catalog::manifest(state, "codex")?
        .configuration
        .presets
        .into_iter()
        .find(|p| !p.is_default)
        .unwrap();
    let full = format!("codex/{}", preset.id);
    let (model, effort) = catalog::pair(&preset);
    let d = catalog::definition(
        state,
        &Fields {
            name: "model".into(),
            runtime: "codex".into(),
            backend: "codex.openai".into(),
            account_id: account.clone(),
            model,
            effort,
            allow_session_override: true,
        },
        Some(&full),
    )?;
    let key = json!(["codex", account, full]).to_string();
    let alias = db
        .create_agent(OWNER_ID, "old-model", &d, Some(&key))
        .await?;
    Ok((account, alias, preset))
}

#[cfg(test)]
pub(super) fn signed_default(
    state: &AppState,
    account: &str,
    interactive: bool,
) -> Result<AgentRevision> {
    let preset = catalog::manifest(state, "codex")?
        .configuration
        .presets
        .into_iter()
        .find(|p| p.is_default)
        .unwrap();
    let (model, effort) = catalog::pair(&preset);
    catalog::definition(
        state,
        &Fields {
            name: "Manual".into(),
            runtime: "codex".into(),
            backend: "codex.openai".into(),
            account_id: account.to_owned(),
            model,
            effort,
            allow_session_override: interactive,
        },
        Some(&format!("codex/{}", preset.id)),
    )
}

/// The owner signs in to this Codex account on this Machine, which is enrolled. All
/// of it is a record in the Store.
#[cfg(test)]
pub(in crate::server) async fn signed_in(
    store: &crate::store::Store,
    (account, machine): (crate::provider_account::ProviderAccountId, &str),
    (version, digest): (&str, &str),
    contract: String,
) {
    use crate::provider_account::{NativeIdentity, NativeProfileReceipt};
    use crate::store::provider_accounts::logins::{DispatchScope, NativeCompletion, Request};
    let request = Request {
        account_id: account,
        machine_id: machine.to_owned(),
        provider_version: version.to_owned(),
        generation_digest: digest.to_owned(),
        method: "chatgpt-subscription".into(),
    };
    let claim = store.claim_native_provider_login(OWNER_ID, "login", &request);
    let claim = claim.await.unwrap();
    let recipient = store.machine_encryption_public_key(machine).await.unwrap();
    let scope = DispatchScope {
        registry_revision: store.provider_accounts(OWNER_ID).await.unwrap().revision,
        recipient_fingerprint: crate::digest::hex_sha256(recipient.unwrap().as_bytes()),
    };
    store
        .with_provider_login_dispatch(OWNER_ID, "login", &claim, &scope, || Ok(()))
        .await
        .unwrap();
    let done = NativeCompletion {
        machine_id: request.machine_id,
        recipient_fingerprint: scope.recipient_fingerprint,
        profile: NativeProfileReceipt {
            account_id: request.account_id,
            provider_id: "codex".into(),
            request_id: claim.receipt.request_id,
            generation: claim.receipt.native_generation.unwrap(),
            method: request.method,
            provider_version: request.provider_version,
            generation_digest: request.generation_digest,
            auth_contract_fingerprint: contract,
            identity: NativeIdentity {
                authority: "chatgpt".into(),
                subject: "fixture".into(),
                tenant: Some("fixture".into()),
            },
        },
    };
    let stored = store.record_native_login_completion(OWNER_ID, "login", &done);
    stored.await.unwrap();
    let revision = scope.registry_revision;
    let bound = store.bind_native_login_identity(OWNER_ID, "login", &done, revision);
    bound.await.unwrap();
}
