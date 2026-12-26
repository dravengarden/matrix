use super::*;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::store::provider_accounts::{Change as AccountChange, Mutation, MutationResult};
use cowboy_provider_sdk as provider_sdk;

pub(super) use super::tests_support::seed;

#[tokio::test]
async fn generated_agents_are_unique_idempotent_and_never_widen_accounts() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (id, account) = seed(state, "codex").await?;
    let db = store(state)?;
    let before = db.provider_accounts(OWNER_ID).await?;
    let metadata = db.account_metadata(OWNER_ID, &account).await?.unwrap();
    assert_eq!(metadata.vendor, "openai");
    assert_eq!(metadata.identity_scope, "codex");
    assert_eq!(metadata.kind, "subscription");
    let a = db.agent(OWNER_ID, &id).await?.unwrap();
    assert_eq!(a.name, "codex");
    db.revise_agent(OWNER_ID, &id, 1, "renamed", &a.definition, false)
        .await?;
    startup(state).await;
    assert_eq!(db.agents(OWNER_ID).await?.len(), 2);
    let implicit = read(state, OWNER_ID, Some(&id)).await?;
    let primary = implicit["variant_of"].as_str().unwrap();
    let default = read(state, OWNER_ID, Some(primary)).await?;
    assert_eq!(default["preset"], "codex/astra-6-3-medium");
    assert_eq!(db.provider_accounts(OWNER_ID).await?, before);
    assert_eq!(
        db.account_metadata(OWNER_ID, &account).await?.unwrap(),
        metadata
    );
    for f in db.load_session_folders().await? {
        assert_eq!(
            f.defaults[&crate::session_folders::defaults::DefaultKey::DefaultAgentId].as_deref(),
            Some(id.as_str())
        );
    }
    let b = legacy(state, OWNER_ID, "codex", None, None).await.unwrap();
    assert_eq!(b.id, id);
    db.create_agent(OWNER_ID, "duplicate", &a.definition, None)
        .await?;
    assert_eq!(
        legacy(state, OWNER_ID, "codex", None, None)
            .await
            .unwrap_err(),
        "ambiguous_legacy_target"
    );
    assert_eq!(db.agents(OWNER_ID).await?.len(), 3);
    Ok(())
}

#[tokio::test]
async fn anthropic_agent_resolves_only_to_pinned_machine_on_every_entry_point() -> Result<()> {
    for pinned in [true, false] {
        let fixture = if pinned {
            capability_exposure::test_support::Fixture::with_pins(
                Arc::new(peer_notices::tests::UnusedAgentApi),
                Hub::new(),
                "agents",
                None,
                None,
                &["claude-code=hawk".into(), "matrix-pi-anthropic=hawk".into()],
            )
            .await
        } else {
            peer_notices::tests::fixture().await
        };
        let state = &fixture.state;
        for provider in ["claude-code", "matrix-pi-anthropic"] {
            let (id, account) = seed(state, provider).await?;
            let auth = AuthenticatedProductRequest {
                principal: crate::product_auth::ProductPrincipal {
                    user_id: OWNER_ID.into(),
                    username: "owner".into(),
                    role: crate::admin::AdminRole::Owner,
                },
                caller: crate::prompt_origin::RequestCaller::Person,
                cookie_session: None,
                device_identity: None,
                permissions: None,
            };
            check_stage_pin(state, &id, &account, pinned, provider).await?;
            for runtime in [None, Some("hawk"), Some("other")] {
                let target = json!({"agent_id":id,"machine_id":"project","cwd":"/project","runtime_machine_id":runtime});
                let mut req: NewSessionRequest = serde_json::from_value(target.clone())?;
                let create = prepare_session(state, &auth, &mut req).await;
                let replace = stage_target(state, &auth, Some(target)).await;
                if pinned && runtime != Some("other") {
                    create.unwrap();
                    assert_eq!(req.runtime_machine_id.as_deref(), Some("hawk"));
                    assert_eq!(req.provider_account_id.unwrap().as_str(), account);
                    let (next, staged) = replace.unwrap();
                    assert_eq!(next.unwrap().runtime_machine_id.as_deref(), Some("hawk"));
                    assert_eq!(staged.unwrap().id, id);
                } else {
                    assert_eq!(create.unwrap_err(), "runtime_policy");
                    assert_eq!(replace.unwrap_err(), "runtime_policy");
                }
            }
            let agent = read(state, OWNER_ID, Some(&id)).await?;
            assert_eq!(agent["usable"], pinned, "{agent}");
            for result in [
                resolve(state, OWNER_ID, &id, &Value::Null, true).await,
                resolve(state, OWNER_ID, &id, &Value::Null, false).await,
                legacy(state, OWNER_ID, provider, None, None).await,
            ] {
                if !pinned {
                    assert_eq!(result.unwrap_err(), "runtime_policy");
                    continue;
                }
                let b = result.unwrap();
                assert_eq!(b.pin.as_deref(), Some("hawk"));
                assert_eq!(b.account.as_str(), account);
                assert!(state.supervisor.runtime_allowed(&b.provider, "hawk"));
                assert!(!state.supervisor.runtime_allowed(&b.provider, "other"));
                let observed = calls::TARGET
                    .scope(b, async { calls::account(provider) })
                    .await;
                assert_eq!(observed.unwrap().as_str(), account);
            }
        }
    }
    Ok(())
}

async fn check_stage_pin(
    state: &AppState,
    id: &str,
    account: &str,
    pinned: bool,
    provider: &str,
) -> Result<()> {
    use crate::automations::{capture::build_canonical_bundle, spec::ValidationPolicy};
    let files=BTreeMap::from([
        ("automation.jsonc".into(),json!({
            "schema":"cowboy.automation/v1","slug":"bound","title":"Bound",
            "trigger":{"kind":"manual"},"target":{"machine":"hawk","workspace":{"mode":"context_only"}},
            "agent":{"provider":"codex","account":"acct-1","execution_profile":"read_only_offline","read_confinement":"strict_inputs"},
            "prompt":{"file":"PROMPT.md"}
        }).to_string()),
        ("PROMPT.md".into(),"Do work".into())
    ]);
    let bundle = build_canonical_bundle(files, ValidationPolicy::default())?;
    for runtime in [None, Some("other")] {
        let result = crate::server::automations::api::agent_binding::project(
            state,
            OWNER_ID,
            Some(id),
            bundle.clone(),
            runtime.map(str::to_owned),
        )
        .await;
        if pinned && runtime.is_none() && provider == "matrix-pi-anthropic" {
            // The automation allowlist is narrower than the interactive catalog.
            let (_, code, detail) = result.unwrap_err();
            assert_eq!(code, "invalid_automation_bundle");
            assert!(detail.contains("unsupported_provider"));
        } else if pinned && runtime.is_none() {
            let (captured, binding, selected) = result.unwrap();
            assert_eq!(selected.as_deref(), Some("hawk"));
            assert_eq!(binding.unwrap().account.as_str(), account);
            assert_eq!(captured.spec.agent.account.as_deref(), Some(account));
        } else {
            assert_eq!(result.unwrap_err().1, "runtime_policy");
        }
    }
    Ok(())
}

#[tokio::test]
async fn automation_uses_default_model_and_only_restages_binding_edits() -> Result<()> {
    use crate::server::automations::api::{StageRequest, stage_inner};
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (id, account) = seed(state, "codex").await?;
    let db = store(state)?;
    db.execute_for_test(r#"UPDATE machines SET public_key='fixture-key', inventory='{"workspaces":[{"id":"project","display_name":"Project","canonical_path":"/srv/project"}]}' WHERE id='ovh'"#).await?;
    let p = catalog::manifest(state, "codex")?
        .configuration
        .presets
        .remove(0);
    let (model, effort) = catalog::pair(&p);
    let view = mutate(
        state,
        OWNER_ID,
        Change::Patch(
            id.clone(),
            json!({"expected_revision":1,"model":model,"effort":effort}),
        ),
    )
    .await?;
    assert_eq!(view["automation_model_note"], AUTOMATION_MODEL_NOTE);
    assert_eq!(view["revision"], 2);
    let config = json!({
        "schema":"cowboy.automation/v1","slug":"report","title":"Report",
        "trigger":{"kind":"manual"},"target":{"machine":"ovh","workspace":{"mode":"project_checkout","project":"project"}},
        "agent":{"provider":"auto","execution_profile":"trusted_unattended","read_confinement":"host_wide_acknowledged"},
        "prompt":{"file":"PROMPT.md"}
    });
    let request: StageRequest =
        serde_json::from_value(json!({"operation_id":"agent-stage","agent_id":id,
        "files":{"automation.jsonc":config.to_string(),"PROMPT.md":"Summarize changes"}}))?;
    let home = crate::server::home_admission_http::Automations::install(state).await;
    let ledger = state.automations.ledger().unwrap();
    let staged = stage_inner(state, OWNER_ID, "report", request, None, None)
        .await
        .unwrap();
    assert_eq!(
        staged.revision.provider_account_id.as_deref(),
        Some(account.as_str())
    );
    assert_eq!(staged.revision.provider_id, "codex");
    let head = staged.revision.id;
    let snapshot = ledger.automation_binding(OWNER_ID, &head).await?.unwrap();
    let payload: Value = serde_json::from_str(&snapshot.payload)?;
    for key in ["model", "effort", "preset"] {
        assert_eq!(payload.get(key), Some(&Value::Null));
    }
    let view = mutate(
        state,
        OWNER_ID,
        Change::Patch(
            id.clone(),
            json!({"expected_revision":2,"model":null,"effort":null}),
        ),
    )
    .await?;
    assert!(view.get("staged_automation_revisions").is_none());
    assert_eq!(
        ledger.automation_agent_targets(OWNER_ID, &id).await?[0].1,
        head
    );
    let revision = db.provider_accounts(OWNER_ID).await?.revision;
    let MutationResult::Applied(created) = db
        .mutate_provider_accounts(
            OWNER_ID,
            "another-account",
            &Mutation {
                expected_revision: revision,
                change: AccountChange::Create {
                    provider_id: "codex".into(),
                    label: "second".into(),
                },
            },
        )
        .await?
    else {
        anyhow::bail!("missing account")
    };
    let view = mutate(
        state,
        OWNER_ID,
        Change::Patch(
            id.clone(),
            json!({"expected_revision":3,"account_id":created.account_id}),
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(view.to_string(), "agent_identity_fixed");
    assert_eq!(db.agent(OWNER_ID, &id).await?.unwrap().current_revision, 3);
    assert_eq!(
        ledger.automation_agent_targets(OWNER_ID, &id).await?[0].1,
        head
    );
    assert_eq!(
        ledger
            .executable_automation_revision(&head)
            .await?
            .unwrap()
            .provider_account_id,
        Some(account)
    );
    home.close().await;
    Ok(())
}

#[tokio::test]
async fn claude_native_custody_backfills_repairs_and_never_enters_portable_delivery() -> Result<()>
{
    let fixture = capability_exposure::test_support::Fixture::with_pins(
        Arc::new(peer_notices::tests::UnusedAgentApi),
        Hub::new(),
        "agents",
        None,
        None,
        &["claude-code=ovh".into()],
    )
    .await;
    let state = &fixture.state;
    let (id, account) = seed(state, "claude-code").await?;
    let db = store(state)?;
    let (_, key) = seed(state, "matrix-pi-anthropic").await?;
    let original = db.account_metadata(OWNER_ID, &account).await?.unwrap();
    assert_eq!(original.kind, "subscription");
    assert_eq!(original.custody, "machine_native");
    let manifest = catalog::manifest(state, "claude-code")?;
    assert!(crate::provider_catalog::account_vault_contract(
        &manifest.authentication
    ));
    assert!(catalog::pinned_subscription(&catalog::method(&manifest)?));
    db.execute_for_test(
        "UPDATE account_metadata SET custody='portable' WHERE identity_scope='claude-code'",
    )
    .await?;
    assert_eq!(
        db.account_metadata(OWNER_ID, &account)
            .await?
            .unwrap()
            .custody,
        "portable"
    );
    for _ in 0..2 {
        startup(state).await;
        assert_eq!(
            db.account_metadata(OWNER_ID, &account).await?.unwrap(),
            original
        );
        let binding = resolve(state, OWNER_ID, &id, &Value::Null, false)
            .await
            .unwrap();
        assert_eq!(binding.pin.as_deref(), Some("ovh"));
        assert_eq!(binding.account.as_str(), account);
        assert!(
            state
                .provider_catalog
                .portable_account_scope(&binding.provider)
                .is_empty()
        );
        assert!(
            !state
                .provider_catalog
                .subscription_account_providers()
                .contains(&binding.provider)
        );
        for provider in [&*binding.provider, "claude-code.anthropic"] {
            assert_eq!(
                crate::provider_account::portable_credentials_allowed(&binding.account, provider),
                Err("native_owned_credentials_required")
            );
        }
    }
    let metadata = db.account_metadata(OWNER_ID, &key).await?.unwrap();
    assert_eq!(metadata.kind, "api_key");
    assert_eq!(metadata.custody, "portable");
    assert_eq!(
        db.account_metadata(OWNER_ID, &account).await?.unwrap(),
        original
    );
    Ok(())
}

#[tokio::test]
async fn web_agent_contract_round_trips_the_owner_form() -> Result<()> {
    use tower::ServiceExt as _;
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (_, account) = seed(state, "codex").await?;
    let client = routes()
        .with_state(state.clone())
        .layer(Extension(AuthenticatedProductRequest {
            principal: crate::product_auth::ProductPrincipal {
                user_id: OWNER_ID.into(),
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            caller: crate::prompt_origin::RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        }));
    let send = |verb: &str, path: &str, body: Value| {
        let req = axum::http::Request::builder()
            .method(verb)
            .uri(path)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let client = client.clone();
        async move {
            let res = client.oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            let data: Value = serde_json::from_slice(&bytes).unwrap();
            assert!(status.is_success(), "{status} {data}");
            data
        }
    };
    let options = send("GET", "/api/agents/options", Value::Null).await;
    let runtime = options["runtimes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "codex")
        .unwrap();
    let backend = runtime["backends"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == "codex.openai")
        .unwrap();
    assert_eq!(backend["accounts"][0]["id"], account);
    let db = store(state)?;
    let schema = db
        .account_metadata(OWNER_ID, &account)
        .await?
        .unwrap()
        .credential_schema;
    db.backfill_account_groups(OWNER_ID, |_| {
        Some(crate::store::provider_accounts::identities::Method {
            kind: provider_sdk::backend::CredentialKind::Subscription,
            schema: schema.clone(),
        })
    })
    .await?;
    db.execute_for_test("UPDATE identities SET handle='pika'")
        .await?;
    let choice = &backend["choices"][0];
    let mut draft = json!({"name":"Web form","runtime":runtime["id"],"backend":backend["id"],"account_id":account,"model":choice["model"],"effort":choice["effort"],"allow_session_override":false});
    let created = send("POST", "/api/agents", draft.clone()).await;
    assert_eq!(created["automation_model_note"], AUTOMATION_MODEL_NOTE);
    let path = format!("/api/agents/{}", created["id"].as_str().unwrap());
    assert_eq!(created, send("GET", &path, Value::Null).await);
    draft["expected_revision"] = created["revision"].clone();
    draft["name"] = json!("Edited");
    let edited = send("PATCH", &path, draft).await;
    assert_eq!(edited["revision"], 2);
    assert!(
        mutate(
            state,
            OWNER_ID,
            Change::Duplicate(created["id"].as_str().unwrap().into(), "Copy".into())
        )
        .await
        .is_err()
    );
    let archived = send(
        "POST",
        &format!("{path}/archive"),
        json!({"expected_revision":2}),
    )
    .await;
    assert_eq!(archived["archived"], true);
    let list = send("GET", "/api/agents", Value::Null).await;
    assert!(list["agents"].as_array().unwrap().contains(&archived));
    assert!(
        send("GET", "/api/agents/migration-report", Value::Null).await["unresolved"].is_array()
    );
    Ok(())
}

#[tokio::test]
async fn generated_variants_keep_legacy_targets_and_use_catalog_overrides() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (implicit, account) = seed(state, "antigravity").await?;
    let config = crate::config::check_text(
        crate::config::Scope::Service,
        &format!(
            "schema = 1\n[accounts]\nnative_claude_sessions = true\nantigravity_admitted = [\"{account}\"]\n"
        ),
        None,
    );
    state.service_config.reload(&config).unwrap();
    let db = store(state)?;
    let registry = db.provider_accounts(OWNER_ID).await?;
    let variant = migration::Reference::new(
        "session",
        "s",
        "antigravity",
        Some(account.clone()),
        Some("gemini-helium-xhigh".into()),
    );
    let (key, mut fields) = variant.resolve(state, &registry)?;
    fields.allow_session_override = false;
    let definition = catalog::definition(state, &fields, variant.preset.as_deref())?;
    let id = db
        .create_agent(OWNER_ID, "helium", &definition, Some(&key))
        .await?;
    defaults::generate(&state.accounts, OWNER_ID).await?;
    defaults::generate(&state.accounts, OWNER_ID).await?;
    let list = read(state, OWNER_ID, None).await?;
    let rows = list["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{list}");
    let visible: Vec<_> = rows.iter().filter(|a| a["variant_of"].is_null()).collect();
    assert_eq!(visible.len(), 1);
    let primary = visible[0]["id"].as_str().unwrap();
    assert_eq!(visible[0]["preset"], "antigravity/gemini-neon-high");
    assert_eq!(visible[0]["allow_session_override"], true);
    for old in [&implicit, &id] {
        assert_eq!(
            read(state, OWNER_ID, Some(old)).await?["variant_of"],
            primary
        );
    }
    let previous = legacy(
        state,
        OWNER_ID,
        "antigravity",
        Some(&account),
        variant.preset.as_deref(),
    )
    .await
    .unwrap();
    assert_eq!(previous.id, id);
    let pair = json!({"model":fields.model,"effort":fields.effort});
    assert_eq!(
        resolve(state, OWNER_ID, primary, &pair, true)
            .await
            .unwrap()
            .preset,
        previous.preset
    );
    assert_eq!(
        resolve(state, OWNER_ID, primary, &pair, false)
            .await
            .unwrap_err(),
        "override_denied"
    );
    assert_eq!(
        resolve(
            state,
            OWNER_ID,
            primary,
            &json!({"model":"gemini-pro-orchestrator-neon"}),
            true
        )
        .await
        .unwrap()
        .preset
        .as_deref(),
        Some("antigravity/orchestrator-neon")
    );
    for invalid in [
        json!({"model":"missing"}),
        json!({"model":fields.model,"effort":"low"}),
        json!({"effort":1}),
        json!({"account":"other"}),
    ] {
        assert_eq!(
            resolve(state, OWNER_ID, primary, &invalid, true)
                .await
                .unwrap_err(),
            "invalid_override"
        );
    }
    let manual = db
        .create_agent(OWNER_ID, "Manual", &definition, None)
        .await?;
    let custom = read(state, OWNER_ID, Some(&manual)).await?;
    assert!(custom["variant_of"].is_null());
    assert_eq!(
        resolve(state, OWNER_ID, &manual, &json!({"effort":"high"}), true)
            .await
            .unwrap_err(),
        "override_denied"
    );
    Ok(())
}

fn caller(kind: crate::prompt_origin::RequestCaller) -> AuthenticatedProductRequest {
    AuthenticatedProductRequest {
        principal: crate::product_auth::ProductPrincipal {
            user_id: OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller: kind,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    }
}

async fn set_use(
    state: &AppState,
    account: &str,
    value: crate::store::provider_accounts::agent_use::AgentInitiatedUse,
    operation: &str,
) {
    let db = store(state).unwrap();
    let revision = db.provider_accounts(OWNER_ID).await.unwrap().revision;
    provider_accounts::update_value(
        &state.accounts,
        OWNER_ID,
        operation,
        &Mutation {
            expected_revision: revision,
            change: AccountChange::SetAgentInitiatedUse {
                id: account.parse().unwrap(),
                value,
            },
        },
    )
    .await
    .unwrap();
}

/// A session of `account`, as a parent that starts children.
fn parent_on(
    state: &AppState,
    id: &str,
    provider: &str,
    account: &str,
) -> crate::core::SessionMeta {
    state.hub.create_session(crate::core::SessionRegistration {
        id: id.into(),
        provider: provider.into(),
        provider_version: "0.2.59".into(),
        provider_generation_digest: "sha256:test".into(),
        provider_account_id: account.parse().unwrap(),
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
    state.hub.session_info(id).unwrap().meta
}

async fn body_code(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes))),
    )
}

#[tokio::test]
async fn api_key_accounts_refuse_every_agent_initiated_entry_point() -> Result<()> {
    use crate::store::provider_accounts::agent_use::AgentInitiatedUse::{Allow, Deny};
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (_, account) = seed(state, "matrix-pi-anthropic").await?;
    let id: crate::provider_account::ProviderAccountId = account.parse().unwrap();
    // Default for an API-key Account: owner-started only.
    let metadata = store(state)?
        .account_metadata(OWNER_ID, &account)
        .await?
        .unwrap();
    assert_eq!(
        (metadata.kind.as_str(), metadata.agent_initiated_use),
        ("api_key", None)
    );
    let refusal = agent_initiated_allowed(
        &state.accounts,
        OWNER_ID,
        "matrix-pi-anthropic",
        &id,
        CallerKind::AgentInitiated,
    )
    .await
    .unwrap_err();
    assert_eq!(refusal.code, "agent_initiated_use_denied");
    assert_eq!(refusal.account_label, "matrix-pi-anthropic");
    assert!(!refusal.message().contains("sk-"));

    // (a) HTTP / MCP session creation: refused before any session exists.
    let create = |kind| {
        let state = state.clone();
        let auth = caller(kind);
        let account = account.clone();
        async move {
            let body: session_api::AgentCreationBody = serde_json::from_value(json!({
                "provider":"matrix-pi-anthropic","provider_account_id":account,
                "machine_id":"project","cwd":"/project"}))
            .unwrap();
            body_code(
                session_api::api_new_session_with_inheritance(
                    State(state),
                    Extension(auth),
                    None,
                    None,
                    None,
                    Json(body),
                )
                .await,
            )
            .await
        }
    };
    let before = state.hub.session_list().len();
    for kind in [
        crate::prompt_origin::RequestCaller::agent("parent"),
        crate::prompt_origin::RequestCaller::Automation,
    ] {
        let (status, body) = create(kind).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"]["code"], "agent_initiated_use_denied");
        assert_eq!(body["error"]["account"], "matrix-pi-anthropic");
    }
    assert_eq!(state.hub.session_list().len(), before);

    // (c)(f) Managed calls and Route/auto selection never see the Provider.

    // (d) Swarm workers of a session on the Account. The parent exists, but no child row or worker is created.
    let parent = parent_on(state, "parent", "matrix-pi-anthropic", &account);
    assert_eq!(
        initiated::child_allowed(state, &parent)
            .await
            .unwrap_err()
            .code,
        "agent_initiated_use_denied"
    );
    let sub = crate::server::subagents::StartSubagentRequest {
        prompt: "work".into(),
        role: None,
        workspace: "share".into(),
        model: None,
        swarm: crate::runtime_wire::SwarmLaunchPolicy {
            swarm_id: "swarm".into(),
            coordinator_session_id: "parent".into(),
            member_id: "member".into(),
            member_name: "worker".into(),
            depth: 1,
            enable_write_tools: false,
            enable_mcp_tools: false,
        },
    };
    let err = crate::server::subagents::start_subagent(state, "parent", "op-sub", sub)
        .await
        .unwrap_err();
    assert_eq!(err.code, "agent_initiated_use_denied");
    assert!(store(state)?.session_agent_scope("parent", 1).await.is_ok());

    // (e) Unattended automation and cron runs fail with the typed reason.
    assert!(matches!(
        crate::server::automations::engine::admit_account(
            state,
            OWNER_ID,
            "matrix-pi-anthropic",
            &id
        )
        .await,
        Err(crate::server::automations::engine::ProviderBlock::Fail {
            code: "agent_initiated_use_denied",
            ..
        })
    ));

    // The owner allows it; every path admits again.
    set_use(state, &account, Allow, "allow-anthropic").await;
    assert!(initiated::child_allowed(state, &parent).await.is_ok());
    let (status, body) = create(crate::prompt_origin::RequestCaller::agent("parent")).await;
    assert_ne!(
        body["error"]["code"], "agent_initiated_use_denied",
        "{status} {body}"
    );
    // ...and a later switch back refuses new admissions again.
    set_use(state, &account, Deny, "deny-anthropic").await;
    assert!(initiated::child_allowed(state, &parent).await.is_err());
    Ok(())
}

/// Install the package a `provider.json` compiles to: its version and digest.
pub(in crate::server) fn install_source(
    catalog: &crate::provider_catalog::ProviderCatalog,
    raw_manifest: &str,
) -> Result<(String, String)> {
    let source: provider_sdk::StandardProviderSource = serde_json::from_str(raw_manifest)?;
    let package = provider_sdk::build_package(source.compile()?)?;
    Ok(catalog.install_fixture_package(package))
}

async fn seed_pi_account(
    state: &AppState,
    provider: &str,
    raw_manifest: &str,
) -> Result<crate::provider_account::ProviderAccountId> {
    let report = crate::config::check_text(
        crate::config::Scope::Service,
        "schema = 1\n[accounts]\nnative_claude_sessions = true\n",
        None,
    );
    state.service_config.reload(&report).unwrap();
    install_source(&state.provider_catalog, raw_manifest)?;
    let db = store(state)?;
    let rev = db.provider_accounts(OWNER_ID).await?.revision;
    provider_accounts::update_value(
        &state.accounts,
        OWNER_ID,
        &format!("create-{provider}"),
        &Mutation {
            expected_revision: rev,
            change: AccountChange::Create {
                provider_id: provider.into(),
                label: provider.into(),
            },
        },
    )
    .await
    .map_err(|code| anyhow::anyhow!(code))?;
    let registry = db.provider_accounts(OWNER_ID).await?;
    Ok(registry
        .accounts
        .into_iter()
        .find(|a| a.provider_id == provider)
        .context("seeded Pi account missing")?
        .id)
}

#[tokio::test]
async fn matrix_pi_gemini_subscription_defaults_to_allow_and_honors_live_owner_toggles()
-> Result<()> {
    use crate::store::provider_accounts::agent_use::AgentInitiatedUse::{Allow, Deny};
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let account = seed_pi_account(
        state,
        "matrix-pi-gemini",
        include_str!("../../../../plugins/matrix-pi-gemini/provider.json"),
    )
    .await?;
    let metadata = store(state)?
        .account_metadata(OWNER_ID, account.as_str())
        .await?
        .unwrap();
    assert_eq!(metadata.kind, "subscription");
    assert_eq!(metadata.vendor, "google");
    assert_eq!(metadata.agent_initiated_use, None);

    let read = provider_accounts::read_value(&state.accounts, OWNER_ID)
        .await
        .unwrap();
    assert_eq!(read["agent_initiated_use"][account.as_str()], "allow");
    for caller in [CallerKind::PersonInteractive, CallerKind::AgentInitiated] {
        agent_initiated_allowed(
            &state.accounts,
            OWNER_ID,
            "matrix-pi-gemini",
            &account,
            caller,
        )
        .await
        .unwrap();
    }

    // Owner toggles to deny: reflected in read_value and enforced at admission.
    set_use(state, account.as_str(), Deny, "deny-pi-gemini").await;
    let read = provider_accounts::read_value(&state.accounts, OWNER_ID)
        .await
        .unwrap();
    assert_eq!(read["agent_initiated_use"][account.as_str()], "deny");
    assert_eq!(
        agent_initiated_allowed(
            &state.accounts,
            OWNER_ID,
            "matrix-pi-gemini",
            &account,
            CallerKind::AgentInitiated,
        )
        .await
        .unwrap_err()
        .code,
        initiated::DENIED
    );
    agent_initiated_allowed(
        &state.accounts,
        OWNER_ID,
        "matrix-pi-gemini",
        &account,
        CallerKind::PersonInteractive,
    )
    .await
    .unwrap();

    // Owner toggles back to allow: reflected in read_value and admitted again.
    set_use(state, account.as_str(), Allow, "allow-pi-gemini").await;
    let read = provider_accounts::read_value(&state.accounts, OWNER_ID)
        .await
        .unwrap();
    assert_eq!(read["agent_initiated_use"][account.as_str()], "allow");
    agent_initiated_allowed(
        &state.accounts,
        OWNER_ID,
        "matrix-pi-gemini",
        &account,
        CallerKind::AgentInitiated,
    )
    .await
    .unwrap();
    Ok(())
}

#[tokio::test]
async fn matrix_pi_api_key_accounts_default_to_deny_and_honor_owner_allow_toggle() -> Result<()> {
    use crate::store::provider_accounts::agent_use::AgentInitiatedUse::{Allow, Deny};
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    for (provider, raw) in [
        (
            "matrix-pi-openai",
            include_str!("../../../../plugins/matrix-pi-openai/provider.json"),
        ),
        (
            "matrix-pi-anthropic",
            include_str!("../../../../plugins/matrix-pi-anthropic/provider.json"),
        ),
        (
            "matrix-pi-deepseek",
            include_str!("../../../../plugins/matrix-pi-deepseek/provider.json"),
        ),
    ] {
        let account = seed_pi_account(state, provider, raw).await?;
        let metadata = store(state)?
            .account_metadata(OWNER_ID, account.as_str())
            .await?
            .unwrap();
        assert_eq!(metadata.kind, "api_key", "{provider}");
        assert_eq!(metadata.agent_initiated_use, None, "{provider}");
        let read = provider_accounts::read_value(&state.accounts, OWNER_ID)
            .await
            .unwrap();
        assert_eq!(
            read["agent_initiated_use"][account.as_str()],
            "deny",
            "{provider}"
        );
        agent_initiated_allowed(
            &state.accounts,
            OWNER_ID,
            provider,
            &account,
            CallerKind::PersonInteractive,
        )
        .await
        .unwrap();
        assert_eq!(
            agent_initiated_allowed(
                &state.accounts,
                OWNER_ID,
                provider,
                &account,
                CallerKind::AgentInitiated,
            )
            .await
            .unwrap_err()
            .code,
            initiated::DENIED,
            "{provider}"
        );

        set_use(state, account.as_str(), Allow, &format!("allow-{provider}")).await;
        let read = provider_accounts::read_value(&state.accounts, OWNER_ID)
            .await
            .unwrap();
        assert_eq!(
            read["agent_initiated_use"][account.as_str()],
            "allow",
            "{provider}"
        );
        agent_initiated_allowed(
            &state.accounts,
            OWNER_ID,
            provider,
            &account,
            CallerKind::AgentInitiated,
        )
        .await
        .unwrap();

        set_use(state, account.as_str(), Deny, &format!("deny-{provider}")).await;
        assert_eq!(
            agent_initiated_allowed(
                &state.accounts,
                OWNER_ID,
                provider,
                &account,
                CallerKind::AgentInitiated,
            )
            .await
            .unwrap_err()
            .code,
            initiated::DENIED,
            "{provider}"
        );
    }

    // Missing or contradictory metadata still fails closed even with stored allow.
    for provider in ["matrix-pi", "matrix-pi-future"] {
        assert_eq!(
            agent_initiated_allowed(
                &state.accounts,
                OWNER_ID,
                provider,
                &Default::default(),
                CallerKind::AgentInitiated,
            )
            .await
            .unwrap_err()
            .code,
            initiated::DENIED,
            "{provider}"
        );
    }
    let db = store(state)?;
    let openai = db
        .provider_accounts(OWNER_ID)
        .await?
        .accounts
        .into_iter()
        .find(|a| a.provider_id == "matrix-pi-openai")
        .unwrap()
        .id;
    set_use(state, openai.as_str(), Allow, "allow-before-corrupt").await;
    db.execute_for_test(&format!(
        "UPDATE account_metadata SET kind='subscription' WHERE account_id='{}'",
        openai.as_str()
    ))
    .await?;
    assert_eq!(
        initiated::effective_use(&state.accounts, OWNER_ID, "matrix-pi-openai", &openai).await,
        Deny
    );
    assert_eq!(
        agent_initiated_allowed(
            &state.accounts,
            OWNER_ID,
            "matrix-pi-openai",
            &openai,
            CallerKind::AgentInitiated,
        )
        .await
        .unwrap_err()
        .code,
        initiated::DENIED
    );
    Ok(())
}

#[tokio::test]
async fn owner_started_sessions_use_deny_accounts() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (id, account) = seed(state, "matrix-pi-anthropic").await?;
    let account_id: crate::provider_account::ProviderAccountId = account.parse().unwrap();
    assert!(
        agent_initiated_allowed(
            &state.accounts,
            OWNER_ID,
            "matrix-pi-anthropic",
            &account_id,
            CallerKind::PersonInteractive,
        )
        .await
        .is_ok()
    );
    let auth = caller(crate::prompt_origin::RequestCaller::Person);
    assert_eq!(CallerKind::of(&auth), CallerKind::PersonInteractive);
    // Same Account, same request shape: the person is never refused for it.
    let body: session_api::AgentCreationBody = serde_json::from_value(json!({
        "agent_id":id,"machine_id":"project","cwd":"/project"}))
    .unwrap();
    let (status, body) = body_code(
        session_api::api_new_session_with_inheritance(
            State(state.clone()),
            Extension(auth),
            None,
            None,
            None,
            Json(body),
        )
        .await,
    )
    .await;
    assert_ne!(
        body["error"]["code"], "agent_initiated_use_denied",
        "{status} {body}"
    );
    // Owner prompts and steering on existing sessions are unaffected: no
    // admission path of an existing session consults the policy.
    let agent = read(state, OWNER_ID, Some(&id)).await?;
    assert_eq!(agent["agent_initiated"], false, "{agent}");
    Ok(())
}

#[tokio::test]
async fn unclassified_named_accounts_fail_closed_but_the_ambient_default_does_not() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let db = store(state)?;
    let revision = db.provider_accounts(OWNER_ID).await?.revision;
    let MutationResult::Applied(created) = db
        .mutate_provider_accounts(
            OWNER_ID,
            "unclassified",
            &Mutation {
                expected_revision: revision,
                change: AccountChange::Create {
                    provider_id: "codex".into(),
                    label: "Unclassified".into(),
                },
            },
        )
        .await?
    else {
        anyhow::bail!("create refused")
    };
    // No metadata row and no signed manifest: nothing classifies the Account.
    assert!(
        db.account_metadata(OWNER_ID, created.account_id.as_str())
            .await?
            .is_none()
    );
    use crate::store::provider_accounts::agent_use::AgentInitiatedUse::{Allow, Deny};
    assert_eq!(
        initiated::effective_use(&state.accounts, OWNER_ID, "codex", &created.account_id).await,
        Deny
    );
    let refusal = agent_initiated_allowed(
        &state.accounts,
        OWNER_ID,
        "codex",
        &created.account_id,
        CallerKind::AgentInitiated,
    )
    .await
    .unwrap_err();
    assert_eq!(refusal.account_label, "Unclassified");
    // The legacy ambient default has no metadata row by construction.
    assert_eq!(
        initiated::effective_use(&state.accounts, OWNER_ID, "codex", &Default::default()).await,
        Allow
    );
    Ok(())
}

#[tokio::test]
async fn agent_facing_agent_lists_hide_owner_started_only_agents() -> Result<()> {
    let fixture = capability_exposure::test_support::Fixture::with_pins(
        Arc::new(peer_notices::tests::UnusedAgentApi),
        Hub::new(),
        "agents",
        None,
        None,
        &["matrix-pi-anthropic=hawk".into()],
    )
    .await;
    let state = &fixture.state;
    let (id, account) = seed(state, "matrix-pi-anthropic").await?;
    let list = |kind| {
        let state = state.clone();
        async move {
            body_code(list(State(state), Extension(caller(kind))).await)
                .await
                .1
        }
    };
    let find = |body: &Value| {
        body["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .cloned()
            .unwrap()
    };
    let owner = find(&list(crate::prompt_origin::RequestCaller::Person).await);
    assert_eq!(owner["agent_initiated"], false);
    assert_eq!(
        owner["usable"], true,
        "owners keep the complete list: {owner}"
    );
    let agent = find(&list(crate::prompt_origin::RequestCaller::agent("parent")).await);
    assert_eq!(agent["agent_initiated"], false);
    assert_eq!(agent["usable"], false);
    assert_eq!(agent["unusable_reason"], "agent_initiated_use_denied");
    // Once the owner opts this API-key Account in, agents see it as usable.
    set_use(
        state,
        &account,
        crate::store::provider_accounts::agent_use::AgentInitiatedUse::Allow,
        "allow-pi-list",
    )
    .await;
    let owner = find(&list(crate::prompt_origin::RequestCaller::Person).await);
    assert_eq!(owner["agent_initiated"], true);
    assert_eq!(owner["usable"], true);
    let agent = find(&list(crate::prompt_origin::RequestCaller::agent("parent")).await);
    assert_eq!(agent["agent_initiated"], true);
    assert_eq!(agent["usable"], true);
    Ok(())
}

#[tokio::test]
async fn an_agent_cannot_stage_a_legacy_next_agent_on_an_owner_started_only_account() -> Result<()>
{
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (_, session) = tests_support::deny_parent(state, "ctx").await;
    let meta = state.hub.session_info(&session).unwrap().meta;
    store(state)?.insert_session(&meta).await?;
    let account = meta.provider_account_id.clone();
    let edit = |account: &crate::provider_account::ProviderAccountId| -> session_context::Edit {
        serde_json::from_value(json!({"revision":0,"sources":[],"next_agent":{
            "provider":"codex","provider_account_id":account,
            "machine_id":"project","cwd":"/project"}}))
        .unwrap()
    };
    let stage = |kind| {
        let state = state.clone();
        let edit = edit(&account);
        let auth = caller(kind).observe_permissions(&state.hub).unwrap();
        async move {
            body_code(
                session_context::set(
                    State(state),
                    Extension(auth),
                    Path("ctx".into()),
                    Json(edit),
                )
                .await,
            )
            .await
            .1
        }
    };
    let refused = stage(crate::prompt_origin::RequestCaller::agent("ctx")).await;
    assert_eq!(
        refused["error"]["code"], "agent_initiated_use_denied",
        "{refused}"
    );
    assert_eq!(refused["error"]["account"], "OpenAI API", "{refused}");
    // A person's own switch is never refused for the policy.
    let person = stage(crate::prompt_origin::RequestCaller::Person).await;
    assert!(
        !person.to_string().contains("agent_initiated_use_denied"),
        "{person}"
    );
    Ok(())
}

#[tokio::test]
async fn a_selected_agents_new_call_is_refused_with_the_account_label() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (_, session) = tests_support::deny_parent(state, "caller").await;
    let meta = state.hub.session_info(&session).unwrap().meta;
    let binding = Binding {
        pair: None,
        route: None,
        alias: None,
        id: "agent".into(),
        revision: 1,
        provider: "codex".into(),
        account: meta.provider_account_id.clone(),
        preset: None,
        pin: None,
    };
    let refusal = initiated::selected_call_refusal(state, &meta, Some(&binding))
        .await
        .unwrap();
    assert_eq!(refusal["error"]["code"], "agent_initiated_use_denied");
    assert_eq!(refusal["error"]["admission"], "not_submitted");
    assert_eq!(refusal["error"]["account"], "OpenAI API");
    // Without a selected Agent the refusal comes from candidate readiness.
    assert!(
        initiated::selected_call_refusal(state, &meta, None)
            .await
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn portolan_admission_uses_the_catalog_and_account_owner() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (id, _) = seed(state, "codex").await?;
    let mut d = store(state)?
        .agent(OWNER_ID, &id)
        .await?
        .unwrap()
        .definition;
    let first = blueprint_admission(state, OWNER_ID, &d).await?;
    assert!(!first.is_empty());
    assert!(blueprint_admission(state, "unrelated", &d).await.is_err());
    d.backend_id = "missing.backend".into();
    assert!(blueprint_admission(state, OWNER_ID, &d).await.is_err());
    Ok(())
}

#[tokio::test]
async fn card_admission_uses_one_registry_and_separates_readiness_from_policy() -> Result<()> {
    use crate::store::provider_accounts::agent_use::AgentInitiatedUse;
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (agent, account) = seed(state, "codex").await?;
    set_use(state, &account, AgentInitiatedUse::Allow, "cards-allow").await;
    let mut registry = store(state)?.provider_accounts(OWNER_ID).await?;
    let index = registry
        .accounts
        .iter()
        .position(|a| a.id.as_str() == account)
        .unwrap();
    registry.accounts[index].identity_fingerprint = Some("a".repeat(64));
    for enabled in [true, false] {
        let report = crate::config::check_text(
            crate::config::Scope::Service,
            &format!("schema = 1\n[accounts]\nnative_claude_sessions = {enabled}\n"),
            None,
        );
        state.service_config.reload(&report).unwrap();
        let rows = provider_accounts::card_rows(&state.accounts, OWNER_ID, &registry).await?;
        let row = rows.iter().find(|r| r["id"] == account).unwrap();
        assert_eq!(row["ready"], true);
        assert_eq!(row["eligible"], enabled);
        assert!(row.get("identity_fingerprint").is_none());
        let candidates = card_candidates(
            state,
            OWNER_ID,
            &registry,
            std::slice::from_ref(&agent),
            &Default::default(),
            &Value::Null,
        )
        .await?;
        assert_eq!(candidates[0]["usable"], enabled);
    }
    registry.accounts.clear();
    let candidates = card_candidates(
        state,
        OWNER_ID,
        &registry,
        &[agent],
        &Default::default(),
        &Value::Null,
    )
    .await?;
    assert_eq!(candidates[0]["unusable_reason"], "account_unavailable");
    assert!(candidates[0]["account_id"].is_null());
    Ok(())
}

#[tokio::test]
async fn widening_patch_requires_fresh_approval_and_stale_clients_conflict() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (id, _) = seed(state, "codex").await?;
    let auth = caller(crate::prompt_origin::RequestCaller::Person);
    let send = |v| {
        patch(
            State(state.clone()),
            Extension(auth.clone()),
            Path(id.clone()),
            Extension(Arc::new(preferences::Challenges::default())),
            None,
            Json(v),
        )
    };
    assert_eq!(
        send(json!({"expected_revision":1,"allow_session_override":false}))
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        send(json!({"expected_revision":1,"allow_session_override":true}))
            .await
            .status(),
        StatusCode::CONFLICT
    );
    let (m, e) = catalog::pair(&catalog::manifest(state, "codex")?.configuration.presets[0]);
    for fields in [
        json!({"expected_revision":2,"allow_session_override":true}),
        json!({"expected_revision":2,"model":m,"effort":e}),
    ] {
        assert_eq!(
            send(fields).await.status(),
            StatusCode::PRECONDITION_REQUIRED
        );
    }
    assert_eq!(
        store(state)?
            .agent(OWNER_ID, &id)
            .await?
            .unwrap()
            .current_revision,
        2
    );
    Ok(())
}

#[tokio::test]
async fn staged_alias_uses_the_admitted_pair_and_rejects_equal_number_alias_pins() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (_, alias, preset) = tests_support::legacy_variant(state).await?;
    startup(state).await;
    let auth = caller(crate::prompt_origin::RequestCaller::Person);
    let mut target = json!({"agent_id":alias,"machine_id":"project","cwd":"/project"});
    let (_, staged) = stage_target(state, &auth, Some(target.clone()))
        .await
        .unwrap();
    let staged = staged.unwrap();
    assert_ne!(staged.id, alias);
    let mut req: NewSessionRequest = serde_json::from_value(target.clone())?;
    req.agent_id = Some(staged.id.clone());
    req.agent_revision = Some(staged.revision);
    req.preset = staged.preset.clone();
    req.binding = staged_binding(state, OWNER_ID, Some(&staged))
        .await
        .unwrap();
    prepare_session(state, &auth, &mut req).await.unwrap();
    assert_eq!(req.preset, Some(format!("codex/{}", preset.id)));
    assert_eq!(req.binding.unwrap().id, staged.id);
    target["agent_revision"] = json!(staged.revision);
    assert_eq!(
        stage_target(state, &auth, Some(target)).await.unwrap_err(),
        "agent_conflict"
    );
    assert_eq!(
        resolve_pinned(
            state,
            OWNER_ID,
            &alias,
            Some(staged.revision),
            &Value::Null,
            true
        )
        .await
        .unwrap_err(),
        "agent_conflict"
    );
    Ok(())
}

#[tokio::test]
async fn staged_inherited_alias_survives_serialization_and_session_creation() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (account, _, _) = tests_support::legacy_variant(state).await?;
    let db = store(state)?;
    let key = json!(["codex", account, null]).to_string();
    let alias = db.generated_agent_id(OWNER_ID, &key).await?.unwrap();
    startup(state).await;
    let head = db.agent(OWNER_ID, &alias).await?.unwrap().alias_of.unwrap();
    assert!(catalog::preset(&db.agent(OWNER_ID, &head).await?.unwrap().definition).is_some());
    let auth = caller(crate::prompt_origin::RequestCaller::Person);
    let target = json!({"agent_id":alias,"machine_id":"project","cwd":"/project"});
    let (_, staged) = stage_target(state, &auth, Some(target.clone()))
        .await
        .unwrap();
    let mut saved = serde_json::to_value(staged.unwrap())?;
    let staged: crate::session_context::StagedAgent = serde_json::from_value(saved.clone())?;
    let mut req: NewSessionRequest = serde_json::from_value(target)?;
    req.agent_id = Some(head.clone());
    req.agent_revision = Some(staged.revision);
    req.binding = staged_binding(state, OWNER_ID, Some(&staged))
        .await
        .unwrap();
    prepare_session(state, &auth, &mut req).await.unwrap();
    let bound = req.binding.unwrap();
    assert_eq!(bound.id, head);
    assert!(req.preset.is_none() && bound.preset.is_none() && bound.pair.is_none());
    saved.as_object_mut().unwrap().remove("inherited");
    let old = serde_json::from_value(saved)?;
    assert_eq!(
        staged_binding(state, OWNER_ID, Some(&old))
            .await
            .unwrap_err(),
        "agent_conflict"
    );
    Ok(())
}

#[tokio::test]
async fn policy_profiles_product_owner_can_publish_without_admin_session() -> Result<()> {
    use crate::store::policy_profiles::{EffectivePolicy, registry::Resource};
    use tower::ServiceExt as _;
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let db = store(state)?;
    let (id, revision) = db
        .append_resource_revision(
            OWNER_ID,
            &Resource::Profile(EffectivePolicy {
                concurrency: Some(4),
                ..Default::default()
            }),
            None,
            false,
        )
        .await?;
    let client = routes().with_state(state.clone()).layer(Extension(caller(
        crate::prompt_origin::RequestCaller::Person,
    )));
    let path = format!("/api/policy-profiles/{id}/revisions");
    for status in [StatusCode::OK, StatusCode::CONFLICT] {
        let req = axum::http::Request::post(&path)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(
                json!({"expected_revision":revision,"concurrency":2}).to_string(),
            ))?;
        let res = client.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), status);
    }
    assert_eq!(db.profile_head(OWNER_ID, &id).await?.1.concurrency, Some(2));
    let req=axum::http::Request::post("/api/agent-resources").header("content-type","application/json")
        .body(axum::body::Body::from(json!({"definition":{"skill":{"catalog_id":"review","summary":"Review","triggers":[],"runtimes":["codex"],"requires":[]}}}).to_string()))?;
    assert_eq!(client.oneshot(req).await.unwrap().status(), StatusCode::OK);
    Ok(())
}

#[tokio::test]
async fn agent_context_set_refuses_superseded_head_before_saving() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (id, account) = seed(state, "codex").await?;
    let db = store(state)?;
    let meta = parent_on(state, "ctx", "codex", &account);
    db.insert_session(&meta).await?;
    let agent = db.agent(OWNER_ID, &id).await?.unwrap();
    db.revise_agent(OWNER_ID, &id, 1, "Changed", &agent.definition, false)
        .await?;
    let stage = |revision| {
        let auth = caller(crate::prompt_origin::RequestCaller::agent("ctx"))
            .observe_permissions(&state.hub)
            .unwrap();
        let edit = serde_json::from_value(json!({"revision":0,"sources":[],"next_agent":{
            "agent_id":id,"agent_revision":revision,"machine_id":"project","cwd":"/project"
        }}))
        .unwrap();
        async move {
            body_code(
                session_context::set(
                    State(state.clone()),
                    Extension(auth),
                    Path("ctx".into()),
                    Json(edit),
                )
                .await,
            )
            .await
        }
    };
    let (status, body) = stage(1).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["error"]
            .as_str()
            .is_some_and(|s| s.starts_with("Context changed")),
        "{body}"
    );
    let key = crate::session_context::key("ctx");
    assert!(db.get_setting(&key).await?.is_none());
    let (status, body) = stage(2).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        db.get_setting(&key).await?.unwrap()["staged_agent"]["revision"],
        2
    );
    Ok(())
}
