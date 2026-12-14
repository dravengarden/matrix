//! One user-preference service shared by HTTP and the agent dispatcher.
use super::*;
use crate::store::preferences::{
    DELEGATION_SCOPE, PreferenceChange, PreferenceResult, SKILLS_SCOPE, person_only_scope,
};
use serde_json::{Value, json};

fn build_rollover_provider_choices(
    entries: impl IntoIterator<Item = (String, String, bool)>,
) -> Vec<Value> {
    let mut by_id = std::collections::BTreeMap::<String, (String, bool)>::new();
    for (provider_id, display_name, keepalive_independent) in entries {
        if provider_id.trim().is_empty() {
            continue;
        }
        by_id.insert(provider_id, (display_name, keepalive_independent));
    }
    by_id
        .into_iter()
        .map(|(id, (name, keepalive_independent))| {
            json!({
                "id": id,
                "name": name,
                "builtin_idle_minutes": crate::context_rollover::default_idle_minutes(&id),
                "recommended_idle_minutes": crate::context_rollover::recommended_idle_minutes(&id),
                "policy_restricted": false,
                "restriction": Value::Null,
                "keepalive_independent": keepalive_independent,
            })
        })
        .collect()
}

fn rollover_provider_choices(state: &AppState) -> Vec<Value> {
    build_rollover_provider_choices(state.provider_catalog.entries().into_iter().map(|entry| {
        let keepalive_independent = entry
            .manifest
            .host
            .features
            .iter()
            .any(|feature| *feature == cowboy_provider_sdk::HostFeature::CacheProtectionV1);
        (
            entry.provider_id,
            entry.manifest.display.name,
            keepalive_independent,
        )
    }))
}

pub async fn read_value(state: &AppState, owner: &str, scope: &str) -> Result<Value, &'static str> {
    if scope == SKILLS_SCOPE {
        super::cowboy_skills::active_owner(state, owner).await?;
    }
    let unavailable = if scope == SKILLS_SCOPE {
        "preferences_unavailable"
    } else {
        "unavailable"
    };
    let prefs = state
        .store
        .as_ref()
        .ok_or(unavailable)?
        .preferences(owner, scope)
        .await
        .map_err(|_| unavailable)?
        .ok_or("unknown_scope")?;
    if scope == crate::context_rollover::PREFERENCE_SCOPE {
        return Ok(json!({
            "preferences": prefs,
            "providers": rollover_provider_choices(state),
        }));
    }
    if scope != "about" {
        return Ok(json!({"preferences":prefs}));
    }
    let machines = state
        .machine_snapshots
        .load()
        .await
        .map_err(|_| "unavailable")?;
    // Discover names from Plugin metadata; configuring layout must not warm
    // collectors or copy activity/usage payloads into the agent response.
    // A retired legacy card is no usage card any more.
    let mut usage = state.usage.plugin_bindings();
    usage.retain(|binding| {
        !crate::store::provider_accounts::legacy_cards::CARDS.contains(&binding.account.as_str())
    });
    usage.sort_by_key(|binding| binding.order.unwrap_or(u16::MAX));
    let store = state.store.as_ref().ok_or("unavailable")?;
    let registry = store
        .provider_accounts(owner)
        .await
        .map_err(|_| "unavailable")?;
    let mut usage_choices = usage
        .iter()
        .map(|binding| {
            json!({"id":binding.account,"name":binding.product.as_deref().unwrap_or(&binding.account)})
        })
        .collect::<Vec<_>>();
    let identities = store
        .account_groups(owner, &registry, |provider| {
            super::provider_accounts::metadata::group_method(&state.accounts, provider)
        })
        .await
        .unwrap_or_default();
    usage_choices.extend(
        registry
            .accounts
            .iter()
            .map(|account| json!({"id":account.id,"name":account.label,"identity_id":identities.get(account.id.as_str()).map(|g|g.primary_identity_id.as_ref().unwrap_or(&g.identity_id))})),
    );
    Ok(json!({"preferences":prefs,"choices":{
        "usage_order":usage_choices,
        "machine_order":machines.iter().map(|m| json!({"id":m.id,"name":m.display_name})).collect::<Vec<_>>()
    }}))
}

pub async fn update_value(
    state: &AppState,
    owner: &str,
    operation: &str,
    change: &PreferenceChange,
    actor: Option<&crate::core::SessionMeta>,
) -> Result<Value, &'static str> {
    commit_value(state, owner, operation, change, actor, None).await
}
pub async fn commit_value(
    state: &AppState,
    owner: &str,
    operation: &str,
    change: &PreferenceChange,
    actor: Option<&crate::core::SessionMeta>,
    commit: Option<crate::store::portolan::BlueprintCommit<'_>>,
) -> Result<Value, &'static str> {
    if actor.is_some() && person_only_scope(&change.scope) {
        return Err("owner_only_preference");
    }
    if change.scope == SKILLS_SCOPE {
        super::cowboy_skills::active_owner(state, owner).await?;
    }
    let _guard = if change.scope == crate::superagent::SCOPE {
        let guard = superagent::WRITES.lock().await;
        if state
            .store
            .as_ref()
            .ok_or("unavailable")?
            .preference_receipt(owner, operation)
            .await
            .map_err(|_| "unavailable")?
            .is_none()
        {
            if let Some(actor) = actor {
                superagent::validate_editor(state, owner, actor, &change.changes).await?;
            }
            superagent::validate_change(state, owner, &change.changes).await?;
        }
        Some(guard)
    } else {
        None
    };
    if change.scope == crate::store::preferences::DOC_TRANSLATION_SCOPE {
        validate_doc_translation(state, owner, operation, &change.changes).await?;
    }
    let _rollover_write = if change.scope == crate::context_rollover::PREFERENCE_SCOPE {
        Some(
            super::session_context::rollover::policy_lock()
                .write()
                .await,
        )
    } else {
        None
    };
    match state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .update_preferences_as(
            owner,
            operation,
            change,
            actor.map(|a| a.id.as_str()),
            commit,
        )
        .await
        .map_err(|_| "outcome_unknown")?
    {
        PreferenceResult::Applied(prefs) => {
            if prefs.scope != DELEGATION_SCOPE {
                state
                    .hub
                    .announce_preferences(owner, &prefs.scope, prefs.revision);
            }
            Ok(json!({"status":"committed","preferences":prefs}))
        }
        PreferenceResult::Conflict(current) => {
            Ok(json!({"error":{"code":"revision_conflict"},"current":current}))
        }
        PreferenceResult::Invalid(code) => Err(code),
    }
}

/// Owner-scoped references of a document translation patch. Only the patched
/// keys are checked, and only for a new operation (a replayed receipt
/// returns its saved outcome): `account_id` must be a Codex account the
/// caller owns and `machine_id` an enrolled Machine. A later removed account
/// or Machine never blocks editing other fields; it degrades at request time.
async fn validate_doc_translation(
    state: &AppState,
    owner: &str,
    operation: &str,
    changes: &Value,
) -> Result<(), &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let receipt = store
        .preference_receipt(owner, operation)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "translation preference receipt unavailable");
            "unavailable"
        })?;
    if receipt.is_some() {
        return Ok(());
    }
    if let Some(account) = changes.get("account_id").and_then(Value::as_str) {
        let Ok(id) = account.parse::<crate::provider_account::ProviderAccountId>() else {
            return Err("translation_account_invalid");
        };
        if !super::provider_accounts::translation::owns_codex_account(&state.accounts, owner, &id)
            .await?
        {
            return Err("translation_account_invalid");
        }
    }
    if let Some(machine) = changes.get("machine_id").and_then(Value::as_str) {
        let enrolled = store.list_machines().await.map_err(|error| {
            tracing::warn!(%error, "enrolled Machines unavailable");
            "unavailable"
        })?;
        // A revoked Machine is no longer enrolled.
        if !enrolled
            .iter()
            .any(|record| record.id == machine && !record.revoked)
        {
            return Err("translation_machine_invalid");
        }
    }
    Ok(())
}

#[derive(Default, Deserialize)]
pub struct Projection {
    #[serde(default)]
    compact: bool,
}

fn project_superagent(value: &mut Value, compact: bool) {
    if compact {
        for key in ["preferences", "current"] {
            if value[key]["scope"] == crate::superagent::SCOPE {
                value[key]["values"]["configuration"]["sources"] = json!([]);
            }
        }
    }
}

pub async fn read(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(scope): Path<String>,
    Query(projection): Query<Projection>,
) -> Response {
    match read_value(&state, &auth.principal.user_id, &scope).await {
        Ok(mut value) => {
            project_superagent(&mut value, projection.compact);
            value["dataset"] =
                serde_json::to_value(sync_dataset::descriptor(&state.service_id, &auth.principal))
                    .unwrap();
            ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
        }
        Err(code) => (
            if code == "preferences_unavailable" {
                StatusCode::SERVICE_UNAVAILABLE
            } else if code == "permission_denied" {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::BAD_REQUEST
            },
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({"error":{"code":code}})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    #[serde(default)]
    step_up: Option<step_up::StepUp>,
    operation: String,
    #[serde(default)]
    dataset: Option<String>,
    #[serde(flatten)]
    change: PreferenceChange,
}

pub(super) mod step_up;
pub use step_up::Challenges;
type ChallengeContext = (
    Extension<Arc<step_up::Challenges>>,
    Option<Extension<ConnectInfo<SocketAddr>>>,
);
pub async fn update(
    (Extension(challenges), peer): ChallengeContext,
    Path(path): Path<HashMap<String, String>>,
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    headers: HeaderMap,
    Query(projection): Query<Projection>,
    Json(input): Json<Update>,
) -> Response {
    if path
        .get("scope")
        .is_some_and(|scope| scope != &input.change.scope)
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if person_only_scope(&input.change.scope) && !auth.caller.is_person() {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":{"code":"owner_only_preference"}})),
        )
            .into_response();
    }
    // Bind the write to the identity that read the editor, even after a cookie switch.
    if input.change.scope == crate::superagent::SCOPE && !auth.principal.can_reorder() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !headers
        .get("x-cowboy-dataset")
        .and_then(|v| v.to_str().ok())
        .or(input.dataset.as_deref())
        .is_some_and(|v| sync_dataset::matches(&state.service_id, &auth.principal, v))
    {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error":{"code":"dataset_changed"}})),
        )
            .into_response();
    }
    let result = if let Some(step) = &input.step_up {
        step_up::execute(
            &state,
            &auth,
            &challenges,
            peer.map(|Extension(ConnectInfo(addr))| addr),
            &input,
            step,
        )
        .await
    } else {
        update_value(
            &state,
            &auth.principal.user_id,
            &input.operation,
            &input.change,
            None,
        )
        .await
    };
    match result {
        Ok(mut value) => {
            project_superagent(&mut value, projection.compact);
            (
                if value["status"] == "step_up_required" {
                    StatusCode::PRECONDITION_REQUIRED
                } else if value.get("error").is_some() {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::OK
                },
                [(header::CACHE_CONTROL, "no-store")],
                Json(value),
            )
                .into_response()
        }
        Err(code) => (
            if matches!(
                code,
                "outcome_unknown" | "unavailable" | "preferences_unavailable"
            ) {
                StatusCode::SERVICE_UNAVAILABLE
            } else if code == "permission_denied" || code == "owner_only_preference" {
                StatusCode::FORBIDDEN
            } else if code == "operation_retired" {
                StatusCode::GONE
            } else {
                StatusCode::UNPROCESSABLE_ENTITY
            },
            Json(json!({"error":{"code":code}})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preferences_http_input_rejects_authority_and_unknown_fields() {
        let mut input = json!({"operation":"one","scope":"about","expected_revision":0,"changes":{"usage_order":[]}});
        assert!(serde_json::from_value::<Update>(input.clone()).is_ok());
        input["dataset"] = json!("observed-account-dataset");
        assert!(serde_json::from_value::<Update>(input.clone()).is_ok());
        input["owner"] = json!("victim");
        assert!(serde_json::from_value::<Update>(input).is_err());
    }

    #[tokio::test]
    async fn retired_delegation_http_preserves_envelope_and_replays_only_committed_writes() {
        use crate::prompt_origin::RequestCaller;
        use crate::server::capability_exposure::test_support::OWNER_ID;

        async fn body(response: Response) -> (StatusCode, Value) {
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            (status, serde_json::from_slice(&bytes).unwrap())
        }

        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let auth = AuthenticatedProductRequest {
            principal: ProductPrincipal {
                user_id: OWNER_ID.into(),
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            caller: RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        let change = PreferenceChange {
            scope: DELEGATION_SCOPE.into(),
            expected_revision: 0,
            changes: json!({"prefer_sol_for_new_sessions":true}),
        };
        let committed = json!({"scope":"delegation","revision":1,"values":{"prefer_sol_for_new_sessions":true}});
        let hash = crate::admin::hex_sha256(&serde_json::to_vec(&change).unwrap());
        for statement in [
            format!(
                "INSERT INTO user_preferences (owner_user_id, scope, value) VALUES ('{OWNER_ID}', 'delegation', '{committed}')"
            ),
            format!(
                "INSERT INTO user_preference_operations (owner_user_id, operation_id, request_hash, result) VALUES ('{OWNER_ID}', 'legacy', '{hash}', '{committed}')"
            ),
        ] {
            store.execute_for_test(&statement).await.unwrap();
        }

        let dataset = json!(sync_dataset::descriptor(&state.service_id, &auth.principal));
        let get = || {
            read(
                State(state.clone()),
                Extension(auth.clone()),
                Path(DELEGATION_SCOPE.into()),
                Query(Projection::default()),
            )
        };
        let response = get().await;
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let (status, retired) = body(response).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            retired,
            json!({
                "preferences":{"scope":"delegation","revision":1,"values":{"prefer_sol_for_new_sessions":false,"retired":true}},
                "dataset":dataset,
            })
        );

        let put = |operation: &str, change: PreferenceChange, dataset: &str| {
            update(
                (Extension(Arc::default()), None),
                Path(HashMap::new()),
                State(state.clone()),
                Extension(auth.clone()),
                HeaderMap::new(),
                Query(Projection::default()),
                Json(Update {
                    step_up: None,
                    operation: operation.into(),
                    dataset: Some(dataset.into()),
                    change,
                }),
            )
        };
        let dataset_id = dataset["dataset_id"].as_str().unwrap();
        let (status, replayed) = body(put("legacy", change.clone(), dataset_id).await).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            replayed,
            json!({"status":"committed","preferences":committed})
        );
        let (status, refused) = body(put("new", change.clone(), dataset_id).await).await;
        assert_eq!(status, StatusCode::GONE);
        assert_eq!(refused, json!({"error":{"code":"operation_retired"}}));
        let (status, refused) = body(
            put(
                "legacy",
                PreferenceChange {
                    changes: json!({"prefer_sol_for_new_sessions":false}),
                    ..change.clone()
                },
                dataset_id,
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(refused["error"]["code"], "operation_reused");
        let (status, refused) = body(put("legacy", change, "wrong-dataset").await).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(refused["error"]["code"], "dataset_changed");
        assert!(
            store
                .preference_receipt(OWNER_ID, "new")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(body(get().await).await, (StatusCode::OK, retired));
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)] // One owner-scoped HTTP CAS and authentication contract.
    async fn skills_http_is_dataset_bound_person_only_and_migrates_by_group() {
        use crate::prompt_origin::RequestCaller;
        use crate::server::capability_exposure::test_support::OWNER_ID;
        use crate::store::preferences::skills::{DelegationSkillConfig, ReviewSkillConfig};
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        if store.user_by_id(OWNER_ID).await.unwrap().is_none() {
            store
                .insert_user(&crate::store::ProductUser {
                    id: OWNER_ID.into(),
                    username: "owner".into(),
                    password_algo: "fixture".into(),
                    password_hash: "unused".into(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    disabled_at_ms: None,
                })
                .await
                .unwrap();
        }
        let auth = AuthenticatedProductRequest {
            principal: ProductPrincipal {
                user_id: OWNER_ID.into(),
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            caller: RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        async fn body(response: Response) -> (StatusCode, Value) {
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
                .await
                .unwrap();
            (status, serde_json::from_slice(&bytes).unwrap())
        }
        let get = || {
            super::super::cowboy_skills::http_read(State(state.clone()), Extension(auth.clone()))
        };
        let first = get().await;
        assert_eq!(first.headers()[header::CACHE_CONTROL], "no-store");
        let (status, first) = body(first).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(first["revision"], 0);
        assert_eq!(
            first["migrated"],
            json!({"review":false,"delegation":false,"perf":true,"upgrade":true})
        );
        assert_eq!(first["routing_source"]["review"], "legacy_tools");
        assert_eq!(first["skills"].as_array().unwrap().len(), 5);
        assert_eq!(first["configs"], first["defaults"]);
        assert_eq!(first["routing_source"]["perf"], "skills");
        assert_eq!(
            first["configs"]["perf"],
            json!({"default_window":"24h","default_surface":"all","include_lab_checks":true})
        );
        let perf = first["skills"]
            .as_array()
            .unwrap()
            .iter()
            .find(|skill| skill["id"] == "perf")
            .unwrap();
        assert_eq!(perf["slash_command"], "/matrix:perf");
        assert_eq!(perf["legacy_slash_commands"], json!(["/cowboy:perf"]));
        assert_eq!(first["routing_source"]["upgrade"], "skills");
        assert_eq!(first["configs"]["upgrade"], first["defaults"]["upgrade"]);
        let upgrade = first["skills"]
            .as_array()
            .unwrap()
            .iter()
            .find(|skill| skill["id"] == "upgrade")
            .unwrap();
        assert_eq!(upgrade["slash_command"], "/matrix:upgrade");
        assert_eq!(upgrade["legacy_slash_commands"], json!(["/cowboy:upgrade"]));
        let dataset = first["dataset"].as_str().unwrap();
        let put = |caller: RequestCaller, operation: &str, dataset: &str, rev, changes| {
            let mut auth = auth.clone();
            auth.caller = caller;
            update(
                (Extension(Arc::default()), None),
                Path(HashMap::new()),
                State(state.clone()),
                Extension(auth),
                HeaderMap::new(),
                Query(Projection::default()),
                Json(Update {
                    step_up: None,
                    operation: operation.into(),
                    dataset: Some(dataset.into()),
                    change: PreferenceChange {
                        scope: SKILLS_SCOPE.into(),
                        expected_revision: rev,
                        changes,
                    },
                }),
            )
        };
        for caller in [
            RequestCaller::agent("parent"),
            RequestCaller::Automation,
            RequestCaller::cowboy("schedule"),
        ] {
            let (status, refused) =
                body(put(caller, "denied", dataset, 0, json!({"review":null})).await).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(refused["error"]["code"], "owner_only_preference");
        }
        let (status, refused) = body(
            put(
                RequestCaller::Person,
                "wrong",
                "wrong-dataset",
                0,
                json!({"review":null}),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(refused["error"]["code"], "dataset_changed");
        let (status, _) = body(
            put(
                RequestCaller::Person,
                "delegation",
                dataset,
                0,
                json!({"delegation":DelegationSkillConfig::default()}),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, delegated) = body(get().await).await;
        assert_eq!(
            delegated["migrated"],
            json!({"review":false,"delegation":true,"perf":true,"upgrade":true})
        );
        assert_eq!(delegated["routing_source"]["review"], "legacy_tools");
        let (status, committed) = body(
            put(
                RequestCaller::Person,
                "reset",
                dataset,
                1,
                json!({"review":null,"delegation":null}),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(committed["error"]["code"], "step_up_required");
        let PreferenceResult::Applied(approved) = store
            .approved_preferences_for_test(
                OWNER_ID,
                "reset",
                &PreferenceChange {
                    scope: SKILLS_SCOPE.into(),
                    expected_revision: 1,
                    changes: json!({"review":null,"delegation":null}),
                },
            )
            .await
            .unwrap()
        else {
            panic!("approved reset refused")
        };
        assert_eq!(
            approved.values,
            json!({"review":ReviewSkillConfig::default()})
        );
        let (_, migrated) = body(get().await).await;
        assert_eq!(migrated["routing_source"]["review"], "skills");
        assert_eq!(
            migrated["migrated"],
            json!({"review":true,"delegation":false,"perf":true,"upgrade":true})
        );
        let (status, conflict) = body(
            put(
                RequestCaller::Person,
                "stale",
                dataset,
                1,
                json!({"review":null}),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(conflict["error"]["code"], "revision_conflict");
        store.set_user_disabled_at(OWNER_ID, Some(2)).await.unwrap();
        let (status, refused) = body(get().await).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(refused["error"]["code"], "permission_denied");
        let (status, _) = body(
            put(
                RequestCaller::Person,
                "revoked",
                dataset,
                2,
                json!({"review":null}),
            )
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(
            store
                .preference_receipt(OWNER_ID, "revoked")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rollover_provider_choices_emit_honest_defaults_recommendations_and_antigravity_restriction()
    {
        let choices = build_rollover_provider_choices([
            ("claude-code".into(), "Claude Code".into(), false),
            ("codex".into(), "Codex".into(), false),
            ("antigravity".into(), "Antigravity".into(), false),
            (
                "claude-deepseek".into(),
                "Claude Code · DeepSeek".into(),
                true,
            ),
            ("deepseek-harness".into(), "DeepSeek Harness".into(), false),
            ("grok".into(), "Grok".into(), false),
            ("".into(), "Blank".into(), false),
        ]);
        let by_id: std::collections::HashMap<&str, &Value> = choices
            .iter()
            .map(|row| (row["id"].as_str().unwrap(), row))
            .collect();
        assert_eq!(
            by_id.len(),
            6,
            "all active catalog providers kept, blank skipped"
        );
        assert_eq!(by_id["claude-code"]["builtin_idle_minutes"], 60);
        assert_eq!(by_id["claude-code"]["recommended_idle_minutes"], 60);
        assert_eq!(by_id["codex"]["builtin_idle_minutes"], 240);
        assert_eq!(by_id["codex"]["recommended_idle_minutes"], 240);
        assert_eq!(by_id["claude-deepseek"]["recommended_idle_minutes"], 360);
        assert_eq!(by_id["claude-deepseek"]["keepalive_independent"], true);
        assert_eq!(by_id["deepseek-harness"]["recommended_idle_minutes"], 360);
        assert_eq!(by_id["deepseek-harness"]["keepalive_independent"], false);
        assert_eq!(by_id["antigravity"]["builtin_idle_minutes"], 60);
        assert_eq!(by_id["antigravity"]["recommended_idle_minutes"], 60);
        assert_eq!(by_id["antigravity"]["policy_restricted"], false);
        assert_eq!(by_id["antigravity"]["restriction"], Value::Null);
        assert_eq!(by_id["grok"]["recommended_idle_minutes"], Value::Null);
    }
}

#[tokio::test]
async fn portolan_rollover_commit_holds_policy_lock_and_announces_revision() {
    use crate::server::capability_exposure::test_support::OWNER_ID;
    let fixture = crate::server::peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    store
        .start_capture(
            |_| Ok(()),
            super::agent_tools::previous_group,
            Some(OWNER_ID),
            false,
        )
        .await
        .unwrap();
    let epoch = state.hub.rollover_policy_epoch();
    let base = store.portolan_history().await.unwrap().len() as i64;
    let change = PreferenceChange {
        scope: "context_rollover".into(),
        expected_revision: 0,
        changes: json!({"enabled":false}),
    };
    let commit = crate::store::portolan::BlueprintCommit {
        base,
        digest: "plan",
        confirmation: None,
    };
    let read = super::session_context::rollover::policy_lock().read().await;
    let mut write = Box::pin(commit_value(
        state,
        OWNER_ID,
        "policy-write",
        &change,
        None,
        Some(commit),
    ));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(20), &mut write)
            .await
            .is_err()
    );
    drop(read);
    assert_eq!(write.await.unwrap()["status"], "committed");
    assert!(state.hub.rollover_policy_epoch() > epoch);
}
