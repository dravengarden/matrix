use super::*;
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::store::provider_accounts::{Change as AccountChange, Mutation, MutationResult};

pub(super) async fn seed(state: &AppState, provider: &str) -> Result<(String, String)> {
    let report = crate::config::check_text(
        crate::config::Scope::Service,
        "schema = 1\n[accounts]\nnative_claude_sessions = true\n",
        None,
    );
    state.service_config.reload(&report).unwrap();
    let raw = match provider {
        "claude-code" => include_str!("../../../../plugins/claude-code/provider.json"),
        "matrix-pi-anthropic" => {
            include_str!("../../../../plugins/matrix-pi-anthropic/provider.json")
        }
        "antigravity" => include_str!("../../../../plugins/antigravity/provider.json"),
        "codex" => include_str!("../../../../plugins/codex/provider.json"),
        _ => unreachable!(),
    };
    let src: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(raw)?;
    let package = cowboy_provider_sdk::build_package(src.compile()?)?;
    state.provider_catalog.install_fixture_package(package);
    let db = store(state)?;
    let revision = db.provider_accounts(OWNER_ID).await?.revision;
    let MutationResult::Applied(created) = db
        .mutate_provider_accounts(
            OWNER_ID,
            &format!("create-{provider}"),
            &Mutation {
                expected_revision: revision,
                change: AccountChange::Create {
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
    let change = AccountChange::SetDefault {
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
    let staged = stage_inner(state, OWNER_ID, "report", request, None, None)
        .await
        .unwrap();
    assert_eq!(
        staged.revision.provider_account_id.as_deref(),
        Some(account.as_str())
    );
    assert_eq!(staged.revision.provider_id, "codex");
    let head = staged.revision.id;
    let snapshot = db.automation_binding(OWNER_ID, &head).await?.unwrap();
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
    assert_eq!(db.automation_agent_targets(OWNER_ID, &id).await?[0].1, head);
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
    .await?;
    let pending = view["staged_automation_revisions"][0].as_str().unwrap();
    assert_ne!(pending, head);
    assert_eq!(
        db.automation_agent_source(OWNER_ID, pending).await?,
        Some((id, 4))
    );
    let new = db.executable_automation_revision(pending).await?.unwrap();
    assert_eq!(
        new.provider_account_id.as_deref(),
        Some(created.account_id.as_str())
    );
    assert_eq!(new.prompt_text, "Summarize changes");
    assert_eq!(new.approval_status.as_str(), "pending");
    assert_eq!(
        db.executable_automation_revision(&head)
            .await?
            .unwrap()
            .provider_account_id,
        Some(account)
    );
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
    let choice = &backend["choices"][0];
    let mut draft = json!({"name":"Web form","runtime":runtime["id"],"backend":backend["id"],"account_id":account,"model":choice["model"],"effort":choice["effort"],"allow_session_override":true});
    let created = send("POST", "/api/agents", draft.clone()).await;
    assert_eq!(created["automation_model_note"], AUTOMATION_MODEL_NOTE);
    let path = format!("/api/agents/{}", created["id"].as_str().unwrap());
    assert_eq!(created, send("GET", &path, Value::Null).await);
    draft["expected_revision"] = created["revision"].clone();
    draft["name"] = json!("Edited");
    let edited = send("PATCH", &path, draft).await;
    assert_eq!(edited["revision"], 2);
    let copy = send("POST", &format!("{path}/duplicate"), json!({"name":"Copy"})).await;
    assert_ne!(created["id"], copy["id"]);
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
        Some("gemini-hydrogen-xhigh".into()),
    );
    let (key, mut fields) = variant.resolve(state, &registry)?;
    fields.allow_session_override = false;
    let definition = catalog::definition(state, &fields, variant.preset.as_deref())?;
    let id = db
        .create_agent(OWNER_ID, "hydrogen", &definition, Some(&key))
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
