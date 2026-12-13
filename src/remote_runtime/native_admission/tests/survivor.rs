use super::*;
use crate::store::provider_accounts::{
    Change, Mutation, MutationResult,
    logins::{DispatchScope, NativeCompletion, Request},
};

async fn login(
    store: &crate::store::Store,
    account: &crate::provider_account::ProviderAccountId,
    revision: i64,
    version: &str,
    digest: &str,
    package: &cowboy_provider_sdk::ProviderPackage,
) -> Result<(String, NativeCompletion)> {
    let input = Request {
        account_id: account.clone(),
        machine_id: "hawk".into(),
        provider_version: version.to_owned(),
        generation_digest: digest.to_owned(),
        method: "google-subscription".into(),
    };
    let claim = store
        .claim_native_provider_login(OWNER, "login", &input)
        .await?;
    let key = store.machine_encryption_public_key("hawk").await?.unwrap();
    let scope = DispatchScope {
        registry_revision: revision,
        recipient_fingerprint: crate::digest::hex_sha256(key.as_bytes()),
    };
    store
        .with_provider_login_dispatch(OWNER, "login", &claim, &scope, || Ok(()))
        .await?;
    let generation = claim.receipt.native_generation.unwrap();
    let completion = NativeCompletion {
        machine_id: "hawk".into(),
        recipient_fingerprint: scope.recipient_fingerprint,
        profile: crate::provider_account::NativeProfileReceipt {
            account_id: account.clone(),
            provider_id: "antigravity".into(),
            request_id: claim.receipt.request_id,
            generation,
            method: input.method,
            provider_version: version.to_owned(),
            generation_digest: digest.to_owned(),
            auth_contract_fingerprint: package
                .manifest
                .compatibility
                .auth_contract_fingerprint
                .clone(),
            identity: crate::provider_account::NativeIdentity {
                authority: "google".into(),
                subject: "fixture".into(),
                tenant: None,
            },
        },
    };
    store
        .record_native_login_completion(OWNER, "login", &completion)
        .await?;
    store
        .bind_native_login_identity(OWNER, "login", &completion, scope.registry_revision)
        .await?;
    Ok((key, completion))
}

async fn session(
    auth: Option<&crate::provider_service::ProviderAuthService>,
    store: &crate::store::Store,
    catalog: &crate::provider_catalog::ProviderCatalog,
) -> Result<(crate::model::SessionMeta, String, StartSession)> {
    let MutationResult::Applied(created) = store
        .mutate_provider_accounts(
            OWNER,
            "create",
            &Mutation {
                expected_revision: 0,
                change: Change::Create {
                    provider_id: "antigravity".into(),
                    label: "Husky".into(),
                },
            },
        )
        .await?
    else {
        panic!("create account")
    };
    let mut source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
        include_str!("../../../../plugins/antigravity/provider.json"),
    )?;
    source.version = "0.2.91".into();
    let package = cowboy_provider_sdk::build_package(source.compile()?)?;
    let (version, digest) = catalog.install_fixture_package(package.clone());
    let (generation, key, completion) = if let Some(auth) = auth {
        let bundle = crate::machine_protocol::PortableCredentialBundle {
            portable_schema: "antigravity-auth-v1".into(),
            method_id: "google-account".into(),
            values: std::collections::BTreeMap::from([(
                "oauth_token".into(),
                "Zml4dHVyZQ==".into(),
            )]),
        };
        let committed = auth.account(&created.account_id)?.commit_account(
            std::slice::from_ref(&package),
            &bundle,
            "antigravity",
            44,
        )?;
        (committed[0].auth_generation, String::new(), None)
    } else {
        let (key, completion) = login(
            store,
            &created.account_id,
            created.registry.revision,
            &version,
            &digest,
            &package,
        )
        .await?;
        let generation = completion.profile.generation;
        (generation, key, Some(completion))
    };
    let mut row = meta("antigravity", &created.account_id, generation);
    row.cwd = format!("/worktrees/{}", row.id);
    row.workspace_source_path = Some("/sources/project".into());
    row.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
        serde_json::json!({
            "schema":1,"phase":"colocated_v1","pending":{"schema":1,"phase":"colocated_pending_v1",
            "preparation_id":"prep","session_id":row.id,"machine_id":"hawk","workspace_id":"project",
            "source_path":row.workspace_source_path,"account_id":row.provider_account_id},
            "workspace":{"id":"project","worktree_id":row.id,"source_path":row.workspace_source_path,"cwd":row.cwd},
            "worktree_incarnation":"incarnation"
        }),
    ));
    row.agent_session_id = Some("conversation".into());
    row.provider_behavior = Some(package.manifest.runtime.behavior.clone());
    let launch = serde_json::from_value(serde_json::json!({
        "session_id":row.id,"provider":row.provider,"provider_account_id":row.provider_account_id,
        "provider_auth_generation":generation,"provider_version":version,"provider_generation_digest":digest,
        "execution_binding":row.execution_binding,"cwd":row.cwd,"generation":"gen","provider_behavior":row.provider_behavior,"agent_session_id":row.agent_session_id
    }))?;
    let mut next = package.manifest;
    next.version = "0.2.121".into();
    (row.provider_version, row.provider_generation_digest) =
        catalog.install_fixture_package(cowboy_provider_sdk::build_package(next)?);
    if let Some(completion) = completion {
        store
            .insert_native_session(OWNER, "login", &completion, &row)
            .await?;
    } else {
        persist(store, &row).await?;
    }
    Ok((row, key, launch))
}

#[tokio::test]
async fn adopts_surviving_antigravity_worker_after_dormant_repin() -> Result<()> {
    for (portable, bound) in [(true, false), (true, true), (false, false), (false, true)] {
        let root = tempfile::tempdir()?;
        let store = fixture_store(root.path()).await;
        let catalog = Arc::new(crate::provider_catalog::ProviderCatalog::open(
            root.path(),
            Arc::new(crate::plugin_catalog::PluginCatalog::open(
                root.path(),
                None,
            )?),
        )?);
        let auth = Arc::new(crate::provider_service::ProviderAuthService::open(
            &root.path().join("auth"),
        )?);
        let (row, key, launch) =
            session(portable.then_some(auth.as_ref()), &store, &catalog).await?;
        if bound {
            let revision = serde_json::from_value(serde_json::json!({
                "runtime":"antigravity","backend_id":"antigravity.google","account_id":row.provider_account_id,
                "model":"gemini-neon","effort":"high","override_policy":{},"placement":{},"tools":[],
                "mcp_bindings":[],"skills":[],"budgets":{},"concurrency":1,"roles":[],"unattended_eligible":false
            }))?;
            let id = store.create_agent(OWNER, "Gemini", &revision, None).await?;
            store
                .bind_session_agent(OWNER, &row.id, &id, 1, &row.provider)
                .await?;
        }
        assert_eq!(
            store
                .session_agent_scope(&row.id, 1)
                .await?
                .unwrap()
                .agent_id
                .is_some(),
            bound
        );
        let (sink, mut writes) = crate::core::StoreSink::channel(32, Arc::default());
        let hub = Hub::with_store(Some(sink));
        hub.pin_test_runtime("antigravity=hawk");
        assert!(hub.project_persisted_session(row.clone()));
        let mut runtime = RemoteRuntime::for_native_transport_test(hub.clone(), key);
        Arc::get_mut(&mut Arc::get_mut(&mut runtime).unwrap().shared)
            .unwrap()
            .provider_auth = Some(auth);
        runtime.attach_adoption_catalog(catalog);
        runtime.attach_native_admission("hawk".into(), store.clone());
        let worker: WorkerSnapshot = serde_json::from_value(serde_json::json!({
            "session_id":row.id,"worker_epoch":"live","generation":"gen","state":"running",
            "launch":launch,"agent_session_id":row.agent_session_id
        }))?;
        Box::pin(rejects_changed_binding(&runtime, &hub, &row, &worker)).await;
        assert!(runtime.snapshot_native_test(worker.clone()).await);
        assert!(hub.matches_runtime_snapshot_binding(&worker));
        while let Ok(write) = writes.try_recv() {
            if let crate::core::StoreWrite::ReloadProvider(meta) = write {
                store.reload_provider(&meta).await?;
            }
        }
        assert!(runtime.event_native_test(&worker, true, "live").await);
        let mut bytes = Vec::new();
        let command = CoreCommand::EnsureSession {
            session: launch.clone(),
        };
        assert!(runtime.send_native_test(&mut bytes, command).await?);
        assert!(!bytes.is_empty());
        assert_eq!(
            store
                .session_agent_scope(&row.id, 1)
                .await?
                .unwrap()
                .agent_id
                .is_some(),
            bound
        );
        assert_eq!(
            hub.session_info(&row.id)
                .unwrap()
                .meta
                .provider_generation_digest,
            launch.provider_generation_digest
        );
    }
    Ok(())
}

async fn rejects_changed_binding(
    runtime: &RemoteRuntime,
    hub: &Hub,
    row: &crate::model::SessionMeta,
    worker: &WorkerSnapshot,
) {
    let mut current = worker.clone();
    current.worker_epoch = "current".into();
    let launch = current.launch.as_mut().unwrap();
    launch.provider_version.clone_from(&row.provider_version);
    launch
        .provider_generation_digest
        .clone_from(&row.provider_generation_digest);
    assert!(runtime.snapshot_native_test(current).await);
    assert!(
        !snapshot(&runtime.shared, worker, || panic!(
            "displaced current owner"
        ))
        .await
    );
    assert_eq!(
        hub.session_info(&row.id).unwrap().meta.provider_version,
        row.provider_version
    );

    for field in 0..9 {
        let mut bad = worker.clone();
        let spec = bad.launch.as_mut().unwrap();
        match field {
            0 => {
                spec.provider_account_id = "12345678-1234-4123-8123-123456789012".parse().unwrap();
            }
            1 => spec.provider_auth_generation = Some(999),
            2 => spec.provider_generation_digest = "unverified".into(),
            3 => bad.agent_session_id = Some("different".into()),
            4 => bad.state = WorkerState::Exited,
            5 => spec.agent_no = Some(2),
            6 => spec.execution_binding = None,
            7 => {
                spec.account_scope = Some(crate::provider_account::AccountScope {
                    backend_id: "antigravity.google".into(),
                    custody: cowboy_provider_sdk::backend::Custody::MachineNative,
                });
            }
            _ => bad.worker_epoch = "broker-placeholder".into(),
        }
        assert!(!runtime.snapshot_native_test(bad).await, "field {field}");
        assert_eq!(
            hub.session_info(&row.id).unwrap().meta.provider_version,
            row.provider_version
        );
    }
}
