//! Scoped Matrix MCP `matrix_execute` (`control.apply`) & `control.read`
//! adapters for P10-C Portolan B profiles, owner metrics, and sovereign
//! `ask_owner` requests (`chg-m084ea`, `req-v2a106`, `req-v2a108`).

use super::*;
use crate::admin::AdminRole;
use crate::portolan::compiler::{self, canonical};
use crate::store::p10_management::{
    P10ProfileKind, P10ProfileWriteOutcome, PutP10ManagementProfile, compute_profile_payload_digest,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfilePlanInput {
    kind: String,
    slug: String,
    expected_revision: i64,
    fields: Value,
    #[serde(default)]
    dependencies: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileApplyInput {
    kind: String,
    slug: String,
    base: i64,
    expected_revision: i64,
    plan_digest: String,
    fields: Value,
    #[serde(default)]
    dependencies: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum SovereignAction {
    AccountGrantIssue,
    AccountGrantRevoke,
    SovereignCeilingEdit,
    HostFloorEdit,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AskOwnerInput {
    action: SovereignAction,
    summary: String,
    #[serde(default)]
    target: Option<String>,
}

fn control_err<E: std::fmt::Display>(code: &'static str) -> impl FnOnce(E) -> String {
    move |error| {
        tracing::debug!(%error, code, "p10 control error");
        code.to_owned()
    }
}

pub(super) async fn dispatch(
    state: &Arc<AppState>,
    parent: &SessionMeta,
    name: &str,
    input: Value,
    operation: Option<&str>,
    auth: &web::AuthenticatedProductRequest,
) -> Result<Value, String> {
    if auth.principal.role != AdminRole::Owner {
        return Err("permission_denied".into());
    }
    let store = state.store.as_ref().ok_or("unavailable")?;
    let owner = auth.principal.user_id.as_str();
    match name {
        "admission.profiles" => dispatch_read_profiles(store, owner, &input).await,
        "admission.metrics" => {
            only_keys(&input, &[])?;
            let metrics = store
                .p10_owner_admission_metrics(owner)
                .await
                .map_err(control_err("unavailable"))?;
            serde_json::to_value(metrics).map_err(control_err("unavailable"))
        }
        "admission.profile_plan" => dispatch_plan(state, store, owner, parent, auth, input).await,
        "admission.profile_apply" => {
            let op = operation.ok_or("invalid_operation")?;
            dispatch_apply(state, store, owner, parent, auth, input, op).await
        }
        "admission.ask_owner" => dispatch_ask_owner(owner, parent, input),
        _ => Err("unknown_operation".into()),
    }
}

async fn dispatch_read_profiles(
    store: &crate::store::Store,
    owner: &str,
    input: &Value,
) -> Result<Value, String> {
    only_keys(input, &["query"])?;
    let query = input.get("query").unwrap_or(&Value::Null);
    if !query.is_null() {
        only_keys(query, &["kind", "include_archived"])?;
    }
    let kind = query
        .get("kind")
        .and_then(Value::as_str)
        .map(P10ProfileKind::parse)
        .transpose()
        .map_err(control_err("invalid_argument"))?;
    let include_archived = query
        .get("include_archived")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let rows = store
        .p10_list_management_profile_heads(owner, kind, include_archived)
        .await
        .map_err(control_err("unavailable"))?;
    let base = store
        .p10_portolan_watermark()
        .await
        .map_err(control_err("unavailable"))?;
    let profiles: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let payload: Value = serde_json::from_str(&r.payload_json).unwrap_or(Value::Null);
            json!({
                "kind": r.kind,
                "portolan_kind": r.kind.portolan_kind(),
                "slug": r.slug,
                "revision": r.revision,
                "payload": payload,
                "payload_digest": r.payload_digest,
                "archived": r.archived,
                "created_at_ms": r.created_at_ms,
                "operation_id": r.operation_id,
            })
        })
        .collect();
    Ok(json!({ "base": base, "profiles": profiles }))
}

/// A refused project environment as a `rejected` reply, so that the agent
/// learns which field to change.
async fn environment_refusal(
    store: &crate::store::Store,
    owner: &str,
    kind: P10ProfileKind,
    slug: &str,
    fields: &Value,
) -> Result<Option<Value>, String> {
    Ok(
        web::admission_api::profiles::environment_refusal(store, owner, kind, slug, fields)
            .await
            .map_err(str::to_owned)?
            .map(|mut refusal| {
                refusal["status"] = json!("rejected");
                refusal
            }),
    )
}

/// Where the owner reads and approves this change. The request sits in the
/// fragment, so it reaches no server log. It grants nothing: the page shows it
/// against the stored document and the write needs the owner's passkey.
fn review_url(
    public_origins: &[String],
    kind: P10ProfileKind,
    slug: &str,
    revision: i64,
    fields: &Value,
) -> Option<String> {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    if kind != P10ProfileKind::ProjectEnvironment {
        return None;
    }
    let origin = public_origins.first()?.trim_end_matches('/');
    let request = canonical(&json!({"slug": slug, "revision": revision, "fields": fields}));
    Some(format!(
        "{origin}/#environment-request={}",
        URL_SAFE_NO_PAD.encode(request)
    ))
}

async fn dispatch_plan(
    state: &AppState,
    store: &crate::store::Store,
    owner: &str,
    parent: &SessionMeta,
    auth: &web::AuthenticatedProductRequest,
    input: Value,
) -> Result<Value, String> {
    let req: ProfilePlanInput =
        serde_json::from_value(input).map_err(control_err("invalid_argument"))?;
    let kind = P10ProfileKind::parse(&req.kind).map_err(control_err("invalid_argument"))?;
    if let Some(refusal) = environment_refusal(store, owner, kind, &req.slug, &req.fields).await? {
        return Ok(refusal);
    }
    let staged = web::admission_api::profiles::build_p10_plan(
        store,
        owner,
        auth.is_person(),
        kind,
        &req.slug,
        &req.fields,
        &req.dependencies,
    )
    .await
    .map_err(str::to_owned)?;
    if staged.head_revision != req.expected_revision {
        return Ok(json!({
            "status": "rejected",
            "error": "revision_conflict",
            "current_revision": staged.head_revision,
        }));
    }
    let decision = if staged.plan.requires_step_up {
        "require_human_step_up"
    } else {
        "allowed"
    };
    let mut reply = json!({
        "status": "planned",
        "decision": decision,
        "requires_step_up": staged.plan.requires_step_up,
        "plan_digest": staged.plan.digest,
        "owner": owner,
        "actor": parent.id,
        "base": staged.base,
        "expected_revision": staged.head_revision,
        "dependency_revisions": staged.dependency_revisions,
        "ceiling_revisions": staged.ceiling_revisions,
        "impact": staged.plan.impact,
    });
    if staged.plan.requires_step_up {
        reply["ask_owner"] = json!({
            "action": "p10_profile_widening",
            "requires_human_cardea_step_up": true,
            "plan_digest": staged.plan.digest,
            "message": "Bounded widening or incomparable P10 profile change requires a Human with fresh plan-bound Cardea step-up",
        });
        if let Some(url) = review_url(
            &state.public_origins,
            kind,
            &req.slug,
            req.expected_revision,
            &req.fields,
        ) {
            reply["ask_owner"]["review_url"] = json!(url);
        }
    }
    Ok(reply)
}

async fn dispatch_apply(
    state: &AppState,
    store: &crate::store::Store,
    owner: &str,
    parent: &SessionMeta,
    auth: &web::AuthenticatedProductRequest,
    input: Value,
    operation: &str,
) -> Result<Value, String> {
    let req: ProfileApplyInput =
        serde_json::from_value(input).map_err(control_err("invalid_argument"))?;
    let kind = P10ProfileKind::parse(&req.kind).map_err(control_err("invalid_argument"))?;
    if let Some(refusal) = environment_refusal(store, owner, kind, &req.slug, &req.fields).await? {
        return Ok(refusal);
    }
    let staged = web::admission_api::profiles::build_p10_plan(
        store,
        owner,
        auth.is_person(),
        kind,
        &req.slug,
        &req.fields,
        &req.dependencies,
    )
    .await
    .map_err(str::to_owned)?;

    if staged.base != req.base {
        return Ok(json!({
            "status": "rejected",
            "error": "stale_base",
            "current_base": staged.base,
        }));
    }
    if staged.head_revision != req.expected_revision {
        return Ok(json!({
            "status": "rejected",
            "error": "revision_conflict",
            "current_revision": staged.head_revision,
        }));
    }
    if compiler::recheck(&staged.files, &staged.context, &req.plan_digest).is_err() {
        return Ok(json!({
            "status": "rejected",
            "error": "plan_drift_conflict",
        }));
    }
    if staged.plan.requires_step_up {
        let mut reply = json!({
            "status": "rejected",
            "error": "cardea_step_up_required",
            "requires_human_step_up": true,
            "plan_digest": staged.plan.digest,
            "ask_owner": {
                "action": "p10_profile_widening",
                "requires_human_cardea_step_up": true,
                "plan_digest": staged.plan.digest,
                "message": "Agents may only narrow; widening or incomparable changes require a Human with fresh plan-bound Cardea step-up",
            },
        });
        if let Some(url) = review_url(
            &state.public_origins,
            kind,
            &req.slug,
            req.expected_revision,
            &req.fields,
        ) {
            reply["ask_owner"]["review_url"] = json!(url);
        }
        return Ok(reply);
    }

    let payload_json = canonical(&req.fields);
    let payload_digest =
        compute_profile_payload_digest(&payload_json, &staged.resolved_dependencies)
            .map_err(control_err("invalid_argument"))?;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let put = PutP10ManagementProfile {
        owner_user_id: owner.to_owned(),
        kind,
        slug: req.slug,
        expected_revision: req.expected_revision,
        payload_json,
        dependencies: staged.resolved_dependencies,
        payload_digest,
        archived: false,
        actor_id: format!("agent:{}", parent.id),
        operation_id: operation.to_owned(),
        agent_session: Some(parent.id.clone()),
        portolan_base: Some(req.base),
        portolan_digest: Some(staged.plan.digest.clone()),
        privileged: false,
        now_ms,
    };
    match store.p10_put_management_profile(&put, None).await {
        Ok(P10ProfileWriteOutcome::Applied(rec)) => Ok(json!({
            "status": "committed",
            "replayed": false,
            "plan_digest": staged.plan.digest,
            "base": req.base,
            "kind": rec.kind,
            "slug": rec.slug,
            "revision": rec.revision,
            "payload_digest": rec.payload_digest,
        })),
        Ok(P10ProfileWriteOutcome::Replayed(rec)) => Ok(json!({
            "status": "committed",
            "replayed": true,
            "plan_digest": staged.plan.digest,
            "base": req.base,
            "kind": rec.kind,
            "slug": rec.slug,
            "revision": rec.revision,
            "payload_digest": rec.payload_digest,
        })),
        Ok(P10ProfileWriteOutcome::Conflict { current_revision }) => Ok(json!({
            "status": "rejected",
            "error": "revision_conflict",
            "current_revision": current_revision,
        })),
        Err(error) => {
            let msg = error.to_string();
            if msg.contains("stale_base") {
                Ok(json!({ "status": "rejected", "error": "stale_base" }))
            } else if msg.contains("operation_reused") {
                Err("operation_conflict".into())
            } else {
                Err("profile_write_failed".into())
            }
        }
    }
}

/// Person-only sovereign actions (Account Grants, sovereign ceilings, host
/// floors) expose at most `ask_owner` and can NEVER be applied directly by an
/// agent (`req-v2a108`).
fn dispatch_ask_owner(owner: &str, parent: &SessionMeta, input: Value) -> Result<Value, String> {
    let req: AskOwnerInput =
        serde_json::from_value(input).map_err(control_err("invalid_argument"))?;
    let summary = req.summary.trim();
    if summary.is_empty() || summary.len() > 512 || compiler::sensitive(summary) {
        return Err("invalid_argument".into());
    }
    if req
        .target
        .as_deref()
        .is_some_and(|t| t.is_empty() || t.len() > 128 || compiler::sensitive(t))
    {
        return Err("invalid_argument".into());
    }
    Ok(json!({
        "status": "ask_owner_required",
        "applied": false,
        "action": req.action,
        "owner": owner,
        "actor": parent.id,
        "summary": summary,
        "target": req.target,
        "requires_human_cardea_step_up": true,
    }))
}

#[cfg(test)]
mod environment_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::p10_management::{P10ProfileKind, PutP10ManagementProfile};
    use web::capability_exposure::test_support::{Fixture, OWNER_ID};

    async fn settle_control_op(
        store: &crate::store::Store,
        parent: &SessionMeta,
        operation: &str,
    ) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(Some(value)) = store
                    .agent_operation_receipt(OWNER_ID, &parent.id, operation)
                    .await
                    .unwrap()
                {
                    break value;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn mcp_plan_apply_narrows_refuses_widening_detects_drift_and_exposes_ask_owner() {
        let fixture = Fixture::new(Arc::new(crate::server::agent_api::Bridge)).await;
        let state = &fixture.state;
        let parent = fixture.add("p10-mcp-parent", "codex", false).await;
        state.hub.set_setting(
            crate::admin::PERMISSIONS_SETTING.into(),
            json!({"default_role":"operator","grants":[{"account":"owner","role":"owner"}]}),
        );
        let worker = serde_json::from_value(json!({
            "session_id": parent.id,
            "worker_epoch": "worker-one",
            "generation": "worker-build",
            "state": "running",
            "launch": {
                "session_id": parent.id,
                "provider": parent.provider,
                "provider_version": parent.provider_version,
                "provider_generation_digest": parent.provider_generation_digest,
                "provider_behavior": parent.provider_behavior,
                "cwd": parent.cwd,
                "generation": "worker-build"
            }
        }))
        .unwrap();
        let runtime =
            crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), vec![worker]);
        runtime.connect_for_test();
        state
            .runtime_router
            .install(parent.machine_id.clone(), runtime);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let _connection = state.machine_control.install(
            parent.machine_id.clone(),
            "connection".into(),
            true,
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
            tx,
        );

        let store = state.store.as_ref().unwrap();
        let d_or = "a".repeat(64);
        for stmt in [
            format!(
                "INSERT INTO providers VALUES ('{OWNER_ID}','prv-1',1,'openrouter','{d_or}','{{}}')"
            ),
            format!("INSERT INTO models VALUES ('{OWNER_ID}','mdl-1',1,'{{}}')"),
            format!(
                "INSERT INTO offerings VALUES ('{OWNER_ID}','off-1',1,'prv-1',1,'mdl-1',1,'{{}}')"
            ),
            format!(
                "INSERT INTO offerings VALUES ('{OWNER_ID}','off-2',1,'prv-1',1,'mdl-1',1,'{{}}')"
            ),
            "UPDATE machines SET connection_epoch='ep-mcp' WHERE id='ovh'".into(),
        ] {
            store.execute_for_test(&stmt).await.unwrap();
        }
        store
            .start_capture(
                crate::portolan::mirror::validate_projection,
                |_, v| v,
                Some(OWNER_ID),
                true,
            )
            .await
            .unwrap();

        let wide_policy = json!({
            "classes": ["interactive", "delegated"],
            "targets": ["codex", "claude"],
            "tiers": ["routine", "high"],
            "risks": ["routine", "high"],
            "efforts": ["medium", "high"],
            "lineages": ["openai", "anthropic"],
            "offerings": ["off-1", "off-2"],
            "max_depth": 3,
            "design_rounds": 3,
            "implementation_rounds": 3,
            "defer_above_used_percent": 90,
            "remaining_floor_percent": 10,
            "max_age_seconds": 600
        });
        let narrow_policy = json!({
            "classes": ["interactive"],
            "targets": ["codex"],
            "tiers": ["routine"],
            "risks": ["routine"],
            "efforts": ["medium"],
            "lineages": ["openai"],
            "offerings": ["off-1"],
            "max_depth": 1,
            "design_rounds": 1,
            "implementation_rounds": 1,
            "defer_above_used_percent": 80,
            "remaining_floor_percent": 20,
            "max_age_seconds": 300
        });
        let wide_json = canonical(&wide_policy);
        let wide_digest = compute_profile_payload_digest(&wide_json, &[]).unwrap();
        store
            .p10_put_management_profile(
                &PutP10ManagementProfile {
                    owner_user_id: OWNER_ID.into(),
                    kind: P10ProfileKind::CallPolicy,
                    slug: "team-calls".into(),
                    expected_revision: 0,
                    payload_json: wide_json,
                    dependencies: vec![],
                    payload_digest: wide_digest,
                    archived: false,
                    actor_id: format!("person:{OWNER_ID}"),
                    operation_id: "seed-team-calls-1".into(),
                    agent_session: None,
                    portolan_base: None,
                    portolan_digest: None,
                    privileged: false,
                    now_ms: 1_000,
                },
                None,
            )
            .await
            .unwrap();

        // 1. Plan narrowing via matrix_execute (control.apply).
        let plan_req = json!({
            "name": "admission.profile_plan",
            "input": {
                "kind": "call_policy",
                "slug": "team-calls",
                "expected_revision": 1,
                "fields": narrow_policy,
            }
        });
        apply(state, &parent, plan_req, "op-plan-narrow", (0, false))
            .await
            .unwrap();
        let planned = settle_control_op(store, &parent, "op-plan-narrow").await;
        assert_eq!(planned["status"], "planned", "{planned}");
        assert_eq!(planned["decision"], "allowed");
        assert_eq!(planned["requires_step_up"], false);
        let plan_digest = planned["plan_digest"].as_str().unwrap().to_owned();
        let base = planned["base"].as_i64().unwrap();

        // 2. Apply with stale base -> conflict without writes!
        let stale_req = json!({
            "name": "admission.profile_apply",
            "input": {
                "kind": "call_policy",
                "slug": "team-calls",
                "base": base + 99,
                "expected_revision": 1,
                "plan_digest": plan_digest,
                "fields": narrow_policy,
            }
        });
        apply(state, &parent, stale_req, "op-apply-stale", (0, false))
            .await
            .unwrap();
        let stale = settle_control_op(store, &parent, "op-apply-stale").await;
        assert_eq!(stale["status"], "rejected");
        assert_eq!(stale["error"], "stale_base");
        assert_eq!(
            store
                .p10_get_management_profile(
                    OWNER_ID,
                    P10ProfileKind::CallPolicy,
                    "team-calls",
                    None
                )
                .await
                .unwrap()
                .unwrap()
                .revision,
            1
        );

        // R2 #1: Simulate a `machine_seen` heartbeat between MCP `profile_plan` and `profile_apply`!
        // `host_revision` / `plan_digest` MUST NOT drift on volatile `machines.updated_at_ms` updates.
        assert!(
            store
                .machine_seen("ovh", "ep-mcp", Some(&json!({"heartbeat": 99})))
                .await
                .unwrap()
        );

        // 3. Apply valid narrowing plan -> commits revision 2 + Portolan audit/outbox + receipt replay.
        let apply_req = json!({
            "name": "admission.profile_apply",
            "input": {
                "kind": "call_policy",
                "slug": "team-calls",
                "base": base,
                "expected_revision": 1,
                "plan_digest": plan_digest,
                "fields": narrow_policy,
            }
        });
        apply(
            state,
            &parent,
            apply_req.clone(),
            "op-apply-narrow",
            (0, false),
        )
        .await
        .unwrap();
        let applied = settle_control_op(store, &parent, "op-apply-narrow").await;
        assert_eq!(applied["status"], "committed", "{applied}");
        assert_eq!(applied["revision"], 2);
        // Exact idempotent replay returns same receipt without bumping revision.
        let replayed = apply(state, &parent, apply_req, "op-apply-narrow", (0, false))
            .await
            .unwrap();
        assert_eq!(replayed["revision"], 2);
        // matrix_receipt resolves the exact durable receipt.
        let rcpt = receipt(state, &parent, "op-apply-narrow").await.unwrap();
        assert_eq!(rcpt["status"], "committed");
        assert_eq!(rcpt["revision"], 2);
        // Portolan audit & outbox recorded the profile write.
        let history = store.portolan_history().await.unwrap();
        assert!(
            history
                .iter()
                .any(|r| r.projection.contains("call-policies"))
        );

        // 4. Plan & attempt widening back to wide_policy -> requires Cardea step-up; agent apply refused!
        let plan_widen = json!({
            "name": "admission.profile_plan",
            "input": {
                "kind": "call_policy",
                "slug": "team-calls",
                "expected_revision": 2,
                "fields": wide_policy,
            }
        });
        apply(state, &parent, plan_widen, "op-plan-widen", (0, false))
            .await
            .unwrap();
        let planned_w = settle_control_op(store, &parent, "op-plan-widen").await;
        assert_eq!(planned_w["decision"], "require_human_step_up");
        assert_eq!(planned_w["requires_step_up"], true);

        let apply_widen = json!({
            "name": "admission.profile_apply",
            "input": {
                "kind": "call_policy",
                "slug": "team-calls",
                "base": planned_w["base"],
                "expected_revision": 2,
                "plan_digest": planned_w["plan_digest"],
                "fields": wide_policy,
            }
        });
        apply(state, &parent, apply_widen, "op-apply-widen", (0, false))
            .await
            .unwrap();
        let refused_w = settle_control_op(store, &parent, "op-apply-widen").await;
        assert_eq!(refused_w["status"], "rejected");
        assert_eq!(refused_w["error"], "cardea_step_up_required");
        // Head remains at revision 2 (zero writes!).
        assert_eq!(
            store
                .p10_get_management_profile(
                    OWNER_ID,
                    P10ProfileKind::CallPolicy,
                    "team-calls",
                    None
                )
                .await
                .unwrap()
                .unwrap()
                .revision,
            2
        );

        // 5. Sovereign actions expose at most ask_owner and never apply directly.
        let ask_req = json!({
            "name": "admission.ask_owner",
            "input": {
                "action": "account_grant_issue",
                "summary": "Request shareable OpenRouter API grant for member-bob",
                "target": "acct-openrouter-1",
            }
        });
        apply(state, &parent, ask_req, "op-ask-owner", (0, false))
            .await
            .unwrap();
        let asked = settle_control_op(store, &parent, "op-ask-owner").await;
        assert_eq!(asked["status"], "ask_owner_required");
        assert_eq!(asked["applied"], false);
        assert_eq!(asked["requires_human_cardea_step_up"], true);
        assert!(
            store
                .p10_list_owner_account_grants(OWNER_ID, true)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
