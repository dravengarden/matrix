use super::*;
use crate::store::{
    Store,
    provider_accounts::{
        Change, Mutation, MutationResult, logins,
        portable::{PortableCall, Use},
    },
};
use anyhow::Result;
use base64::Engine as _;
use serde_json::json;

#[tokio::test]
async fn sqlite_local_named_registration() -> Result<()> {
    contract("sqlite::memory:").await
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_local_named_registration() -> Result<()> {
    contract(&std::env::var("COWBOY_TEST_POSTGRES_URL")?).await
}

async fn contract(url: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Store::connect(url, dir.path().join("artifacts")).await?;
    db.migrate().await?;
    let key = base64::engine::general_purpose::STANDARD.encode(
        x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([22; 32])).as_bytes(),
    );
    let token = db
        .create_machine_enrollment("named-machine", "Named", 60)
        .await?;
    db.consume_machine_enrollment(&token, &format!("ssh-ed25519 {key}"), &key)
        .await?;
    for provider in ["claude-code", "claude-deepseek"] {
        let revision = db.provider_accounts("local").await?.revision;
        let MutationResult::Applied(created) = db
            .mutate_provider_accounts(
                "local",
                provider,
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
            anyhow::bail!("account refused")
        };
        let mut meta = crate::store::fixtures::session(&format!("named-{provider}"));
        meta.owner_user_id = Some("local".into());
        meta.machine_id = "named-machine".into();
        meta.status = crate::agent_model::Status::Starting;
        meta.provider = provider.into();
        meta.provider_version = "1.0.0".into();
        meta.provider_auth_generation = Some(1);
        meta.provider_generation_digest = "sha256:fixture".into();
        meta.provider_account_id = created.account_id.clone();
        let definition = serde_json::from_value(json!({
            "runtime":"claude-code","backend_id":cowboy_provider_sdk::backend::legacy_backend(provider),
            "account_id":created.account_id.as_str(),"model":null,"effort":null,
            "override_policy":{},"placement":{},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{},"concurrency":1,"roles":[],"unattended_eligible":false
        }))?;
        let agent = db
            .create_agent("local", provider, &definition, None)
            .await?;
        db.index_agent_resources().await?;
        let mut inputs = floors();
        inputs.retain(|f| f.kind != Input::Profile);
        inputs.extend(db.pinned_profiles("local", &agent, 1).await?);
        db.reserve_head_policy(&meta.id, "local", &agent, 1, &inputs)
            .await?;
        if provider == "claude-code" {
            register_native(&db, &meta, &key, created.registry.revision).await?;
        } else {
            for usage in [Use::Insert(&meta), Use::Existing(&meta)] {
                db.with_portable_account(
                    "local",
                    &created.account_id,
                    usage,
                    PortableCall::Registration,
                    |a| a.provider_id == provider,
                    || async { Ok(()) },
                )
                .await?;
            }
            assert!(
                db.with_portable_account(
                    "other",
                    &created.account_id,
                    Use::Existing(&meta),
                    PortableCall::Registration,
                    |_| true,
                    || async { Ok(()) }
                )
                .await
                .is_err()
            );
        }
        assert_eq!(
            db.frozen_policy(&meta.id).await?.unwrap().scope().owner,
            "local"
        );
    }
    assert!(db.user_by_id("local").await?.is_none());
    Ok(())
}

async fn register_native(
    db: &Store,
    meta: &crate::model::SessionMeta,
    key: &str,
    revision: i64,
) -> Result<()> {
    let input = logins::Request {
        account_id: meta.provider_account_id.clone(),
        machine_id: meta.machine_id.clone(),
        provider_version: meta.provider_version.clone(),
        generation_digest: meta.provider_generation_digest.clone(),
        method: "native".into(),
    };
    let claim = db
        .claim_native_provider_login("local", "op-1", &input)
        .await?;
    let scope = logins::DispatchScope {
        registry_revision: revision,
        recipient_fingerprint: crate::digest::hex_sha256(key.as_bytes()),
    };
    db.with_provider_login_dispatch("local", "op-1", &claim, &scope, || Ok(()))
        .await?;
    let completion = logins::tests::build_native_completion(
        &meta.machine_id,
        &crate::digest::hex_sha256(key.as_bytes()),
        &input,
        &claim.receipt.request_id,
        1,
        "contract-v1",
    );
    db.record_native_login_completion("local", "op-1", &completion)
        .await?;
    db.bind_native_login_identity("local", "op-1", &completion, revision)
        .await?;
    db.insert_native_session("local", "op-1", &completion, meta)
        .await?;
    assert!(
        db.native_login_for_registered_session("local", &meta.id)
            .await?
            .is_some()
    );
    assert!(
        db.native_login_for_registered_session("other", &meta.id)
            .await?
            .is_none()
    );
    db.with_native_session_launch_binding("local", "op-1", &completion, meta, |_| async { Ok(()) })
        .await?;
    Ok(())
}
