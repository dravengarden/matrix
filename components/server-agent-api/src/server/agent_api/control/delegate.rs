use super::*;
use crate::provider_account::ProviderAccountId;
use crate::runtime_wire::DelegationLaunchSpec;
use crate::runtime_wire::delegation_goal::{DelegationGoal, MAX_GOAL_TOKEN_BUDGET};
use cowboy_provider_sdk::{CodexDelegationConfig, DelegationRuntimeProfile, DelegationWebSearch};
use web::sol_delegation::gate;

/// Version 4: reviewable resources use the generic docs.present protocol
/// and planner-relayed approval, independent of installed review plugins.
pub(super) const EXECUTOR_CONTRACT_V4: &str = "Deliver, in one turn: implement, test, run the verification, integrate the latest default branch and re-run the verification, then commit on this session's branch with a clear message and report once.
End EVERY turn with these lines:
STATUS: done | done_with_concerns | blocked | needs_context
QUESTION: <only for needs_context/blocked: one concrete decision, with options>
EVIDENCE: <commit hashes, commands run and their result>
Stop with needs_context only for the cases the brief lists. Decide everything else yourself. You talk only to the planner: never ask the human, and never start a login, authorization or approval flow (including ask:true); if one is needed, stop with needs_context naming what the planner must arrange. Only when the brief or repository policy requires human approval of a reviewable deliverable (document, spec or URL), present it via docs.present with request_feedback:true (discover the active review guidance in help:docs). Presentation is not asking the human; then stop with needs_context naming the doc_id. Execute the approved step only when the planner relays explicit approval citing that doc_id and digest.
Finish within your turn: wait for any background command you started in this turn instead of ending the turn. Do not start reviews (review.start / calls.start): the task is complete as specified.";

pub(super) const EXECUTOR_CONTRACT_V4_GOAL: &str = "Complete this delegated task autonomously across as many turns as needed: implement, test, run the verification, integrate the latest default branch and re-run the verification, then commit on this session's branch with a clear message and report once.
End the task with these lines in the terminal report only (do not emit a terminal STATUS on intermediate turns):
STATUS: done | done_with_concerns | blocked | needs_context
QUESTION: <only for needs_context/blocked: one concrete decision, with options>
EVIDENCE: <commit hashes, commands run and their result>
Stop with needs_context only for the cases the brief lists. Decide everything else yourself. You talk only to the planner: never ask the human, and never start a login, authorization or approval flow (including ask:true); if one is needed, stop with needs_context naming what the planner must arrange. Only when the brief or repository policy requires human approval of a reviewable deliverable (document, spec or URL), present it via docs.present with request_feedback:true (discover the active review guidance in help:docs). Presentation is not asking the human; then stop with needs_context naming the doc_id. Execute the approved step only when the planner relays explicit approval citing that doc_id and digest.
Finish within your turn: wait for any background command you started in this turn instead of ending the turn. Do not start reviews (review.start / calls.start): the task is complete as specified.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delegate {
    #[serde(default)]
    preset: Value,
    risk: Option<String>,
    reason: Option<String>,
    role: Option<String>,
    category: Option<String>,
    paths: Option<Vec<String>>,
    traits: Option<Vec<String>>,
    escalated_from: Option<String>,
    escalation_trigger: Option<String>,
    cwd: Option<String>,
    machine_id: Option<String>,
    runtime_machine_id: Option<String>,
    title: String,
    #[serde(default)]
    task_id: Value,
    #[serde(default)]
    owns: Vec<String>,
    base: Option<Value>,
    brief: String,
    wait_ms_before_async: Option<u64>,
    goal_mode: Option<bool>,
    goal_token_budget: Option<u64>,
    memory_recall: Option<bool>,
    web_search: Option<DelegationWebSearch>,
    // Accepted for old clients, but no longer affects routing or admission.
    #[serde(default, rename = "owner_requested")]
    _owner_requested: Option<bool>,
}

fn identifier(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn branch_name(value: &str) -> bool {
    value != "HEAD"
        && !value.starts_with('-')
        && !value.contains("..")
        && !value.ends_with('.')
        && value.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with(".lock")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

fn base_command(base: &Value) -> Result<String, &'static str> {
    let map = base
        .as_object()
        .filter(|map| map.len() == 1)
        .ok_or("invalid_base")?;
    if let Some(sha) = map.get("commit").and_then(Value::as_str)
        && matches!(sha.len(), 40 | 64)
        && sha.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Ok(format!("git merge --no-edit {sha}"));
    }
    if let Some(branch) = map
        .get("branch")
        .and_then(Value::as_str)
        .filter(|branch| branch_name(branch))
    {
        return Ok(format!(
            "git fetch origin {branch} && git merge --no-edit FETCH_HEAD"
        ));
    }
    Err("invalid_base")
}

fn compact_field(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut field: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        field.push('…');
    }
    field
}

impl Delegate {
    fn routing(&self) -> crate::managed_calls::review::RoutingMetadata {
        crate::managed_calls::review::RoutingMetadata {
            role: self.role.clone(),
            category: self.category.clone(),
            paths: self.paths.clone(),
            traits: self.traits.clone(),
            escalated_from: self.escalated_from.clone(),
            escalation_trigger: self.escalation_trigger.clone(),
        }
    }
    fn launch(&self, provider: &str) -> Result<Option<DelegationLaunchSpec>, ActionError> {
        if provider != "codex" {
            if self.memory_recall.is_some() || self.web_search.is_some() {
                return Err(ActionError::argument(
                    "memory_recall and web_search are only valid for codex",
                ));
            }
            return Ok(
                matches!(provider, "antigravity" | "claude-code" | "claude-deepseek").then_some(
                    DelegationLaunchSpec {
                        profile: DelegationRuntimeProfile::ExecutorV1,
                        codex: None,
                    },
                ),
            );
        }
        let config = CodexDelegationConfig {
            memory_recall: self.memory_recall,
            web_search: self.web_search,
            goal_token_budget: self.goal_token_budget,
            ..Default::default()
        };
        Ok(Some(DelegationLaunchSpec {
            profile: DelegationRuntimeProfile::ExecutorV1,
            codex: (!config.is_empty()).then_some(config),
        }))
    }

    fn goal(
        &self,
        provider: &str,
        task: &str,
        paths: &str,
    ) -> Result<Option<DelegationGoal>, &'static str> {
        let enabled = self.goal_mode.unwrap_or(provider == "codex");
        if (enabled && provider != "codex")
            || self
                .goal_token_budget
                .is_some_and(|budget| !enabled || !(1..=MAX_GOAL_TOKEN_BUDGET).contains(&budget))
        {
            return Err("invalid_argument");
        }
        if !enabled {
            return Ok(None);
        }
        // The full brief and exact ownership/base instructions stay in Turn 1.
        // A bounded native objective must not truncate the stopping contract.
        let title = compact_field(&self.title, 160);
        let paths = compact_field(paths, 650);
        let objective = format!(
            "Complete Matrix delegation {task}: {title}. Owned paths: {paths} (follow the exact initial brief). \
             Implement only the brief, test and run its verification, integrate the latest default branch, re-run verification, and commit on this session's branch. \
             Report once with a terminal STATUS: done or STATUS: done_with_concerns and EVIDENCE. \
             If externally blocked or human input/approval is required, stop with STATUS: blocked or STATUS: needs_context, QUESTION and EVIDENCE for the planner; do not ask the human or start approval/login/reviews. Wait for your background commands."
        );
        let goal = DelegationGoal {
            objective,
            token_budget: self.goal_token_budget,
        };
        debug_assert!(goal.valid());
        Ok(Some(goal))
    }

    pub(super) fn prepare(
        hub: &crate::core::Hub,
        actor: &crate::session_folders::FolderActor,
        parent: &SessionMeta,
        input: Value,
    ) -> Result<(Value, Value), ActionError> {
        let request: Self = serde_json::from_value(input).map_err(ActionError::from)?;
        request
            .routing()
            .validate(request.risk.as_deref(), request.reason.as_deref())
            .map_err(ActionError::argument)?;
        let preset = request.preset.as_str().ok_or("invalid_preset")?;
        let (provider, _) = preset
            .split_once('/')
            .filter(|(provider, preset)| identifier(provider) && identifier(preset))
            .ok_or("invalid_preset")?;
        if provider == "codex" && web::codex_models::retired_preset_id(preset) {
            return Err(web::codex_models::RETIRED_CODE.into());
        }
        let task = request
            .task_id
            .as_str()
            .filter(|id| identifier(id))
            .ok_or("invalid_task_id")?;
        let base = request.base.as_ref().map(base_command).transpose()?;
        if request.brief.len() > 64 * 1024
            || request.owns.len() > 32
            || request.owns.iter().any(|path| {
                path.is_empty()
                    || path.starts_with('/')
                    || path.contains(['\\', '\0', '\r', '\n'])
                    || path.split('/').any(|part| part == "..")
            })
        {
            return Err(ActionError::argument(
                "brief must be at most 64 KiB and owns at most 32 non-empty worktree-relative paths without parent traversal",
            ));
        }
        let own_machine = execution_machine(parent).ok_or("machine_scope_denied")?;
        let machine = request.machine_id.as_deref().unwrap_or(&own_machine);
        let bound_workspace = parent.execution_binding.as_ref().and_then(|binding| {
            if binding.is_colocated() {
                binding.colocated().map(|colocated| colocated.workspace.id)
            } else {
                binding.decode().ok().map(|binding| binding.workspace.id)
            }
        });
        let cwd = request
            .cwd
            .as_deref()
            .or(bound_workspace.as_deref())
            .or(parent.workspace_id.as_deref());
        let paths = if request.owns.is_empty() {
            "as stated below".into()
        } else {
            request.owns.join(", ")
        };
        let goal = request.goal(provider, task, &paths).map_err(|_| ActionError::argument(format!(
            "goal_mode:true is only valid for codex; goal_token_budget requires an enabled goal and must be 1..={MAX_GOAL_TOKEN_BUDGET}"
        )))?;
        let launch = request.launch(provider)?;
        let contract = if goal.is_some() {
            EXECUTOR_CONTRACT_V4_GOAL
        } else {
            EXECUTOR_CONTRACT_V4
        };
        let mut prompt = format!(
            "{contract}\n\n[Matrix delegation] task {task} from {} ({}); owned paths: {paths}\n\n",
            parent.id,
            json!(parent.title)
        );
        if let Some(command) = base {
            prompt.push_str(&format!("First, before anything else: {command}\nIf this step fails, report STATUS: blocked without resolving unrelated code.\n\n"));
        }
        prompt.push_str(&request.brief);
        let mut create = json!({"body":{"provider":provider,"preset":preset,"title":request.title,
            "machine_id":machine,"runtime_machine_id":request.runtime_machine_id.as_deref().unwrap_or(machine),"cwd":cwd,"initial_prompt":prompt},
            "notify":true});
        // Use the same effective folder (including an implicit project
        // placement) as ordinary spawn/continuation placement.
        if let Some(folder) = hub
            .continuation_folder(&parent.id, actor)
            .map_err(|_| "folder_unavailable")?
        {
            create["body"]["folder_id"] = json!(folder.unwrap_or_default());
        }
        if let Some(wait) = request.wait_ms_before_async {
            create["wait_ms_before_async"] = json!(wait);
        }
        let mut setting = json!({"task_id":task,"owns":request.owns,"planner":parent.id,
            "base":request.base,"contract":"v4","preset":preset,"goal_mode":goal.is_some()});
        if let Some(runtime) = &request.runtime_machine_id {
            setting["runtime_machine_id"] = json!(runtime);
        }
        let mut routing = json!(request.routing());
        if let Some(risk) = request.risk {
            routing["risk"] = json!(risk);
        }
        if let Some(reason) = request.reason {
            routing["reason"] = json!(reason);
        }
        if routing.as_object().is_some_and(|v| !v.is_empty()) {
            setting["routing"] = routing;
        }
        if let Some(goal) = goal {
            setting["delegation_goal"] = json!(goal);
        }
        // This is a requested profile, not yet a persisted launch. Creation
        // checks the actual pinned generation under its preparation hold.
        if let Some(launch) = launch {
            setting["delegation_launch"] = json!(launch);
        }
        Ok((create, setting))
    }
}

/// Merge only the admitted caller's allowlisted overrides. A configured goal
/// budget is both the default and the maximum, never an expandable allowance.
fn merge_codex_defaults(
    setting: &mut Value,
    defaults: &CodexDelegationConfig,
) -> Result<(), &'static str> {
    let mut launch: DelegationLaunchSpec =
        serde_json::from_value(setting["delegation_launch"].clone())
            .map_err(|_| "invalid_argument")?;
    let overrides = launch.codex.take().unwrap_or_default();
    if let (Some(ceiling), Some(requested)) =
        (defaults.goal_token_budget, overrides.goal_token_budget)
        && requested > ceiling
    {
        return Err("invalid_argument");
    }
    let effective = defaults.merge_over(&overrides);
    effective
        .validate(MAX_GOAL_TOKEN_BUDGET)
        .map_err(|_| "invalid_argument")?;
    if let Some(raw) = setting.get_mut("delegation_goal") {
        let mut goal: DelegationGoal =
            serde_json::from_value(raw.clone()).map_err(|_| "invalid_argument")?;
        goal.token_budget = effective.goal_token_budget;
        *raw = json!(goal);
    }
    launch.codex = (!effective.is_empty()).then_some(effective);
    setting["delegation_launch"] = json!(launch);
    Ok(())
}

pub(super) fn delegated_product_request(
    method: &str,
    path: &str,
    name: &str,
    input: &Value,
    auth: &web::AuthenticatedProductRequest,
    delegation_source: Option<(&SessionMeta, &Value)>,
) -> Result<Request<Body>, &'static str> {
    let mut request = super::product_request(
        method,
        path,
        name,
        input,
        auth,
        delegation_source.map(|(parent, _)| parent),
    )?;
    if let Some((_, setting)) = delegation_source {
        let goal: Option<DelegationGoal> = setting
            .get("delegation_goal")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| "invalid_argument")?;
        // A separate internal typed extension keeps compatibility with the
        // inherited-settings contract and cannot be supplied by HTTP JSON.
        if let Some(goal) = goal {
            request.extensions_mut().insert(goal);
        }
        request
            .extensions_mut()
            .insert(web::SessionDelegationTask::new(setting.clone())?);
    }
    Ok(request)
}

/// Only an admitted, new operation gets here. Reserve its policy slot,
/// resolve the same account as session creation, and pin that selection so
/// a concurrent default-account change cannot create an unchecked executor.
pub(super) async fn admit_target(
    state: &Arc<AppState>,
    auth: &web::AuthenticatedProductRequest,
    parent: &SessionMeta,
    create: &mut Value,
    delegation: &mut Value,
    legacy: bool,
) -> Result<(Option<gate::Reservation>, Option<web::agents::Binding>), Value> {
    let reservation = admit(state, auth, parent, create, delegation).await?;
    let target = if legacy {
        Some(super::agent_target::legacy_delegation(state, &auth.principal.user_id, create).await?)
    } else {
        None
    };
    Ok((reservation, target))
}

/// The reserved delegation's Account, refused for agent-initiated use before
/// any quota refresh against the vendor or placement.
async fn reserved_account(
    state: &Arc<AppState>,
    auth: &web::AuthenticatedProductRequest,
    parent: &SessionMeta,
    (provider, preset): (&str, &str),
    selected: Option<&ProviderAccountId>,
) -> Result<ProviderAccountId, Value> {
    use super::super::super::provider_accounts;
    let owner = &auth.principal.user_id;
    let account = provider_accounts::resolve_for_create(&state.accounts, owner, provider, selected)
        .await
        .map_err(|code| gate::account_unavailable(state, parent, preset, owner, code))?;
    refuse_denied_account(state, auth, provider, Some(&account)).await?;
    Ok(account)
}

pub(super) async fn admit(
    state: &Arc<AppState>,
    auth: &web::AuthenticatedProductRequest,
    parent: &SessionMeta,
    create: &mut Value,
    delegation: &mut Value,
) -> Result<Option<gate::Reservation>, Value> {
    let provider = create["body"]["provider"]
        .as_str()
        .ok_or_else(|| refuse("invalid_preset"))?;
    // Read owner defaults only for a new admitted operation. Retrying an old
    // receipt never depends on current settings or a changed budget ceiling.
    if provider == "codex" {
        let defaults = web::cowboy_skills::read_owner(state, &auth.principal.user_id)
            .await
            .map_err(refuse)?
            .delegation
            .and_then(|config| config.codex)
            .unwrap_or_default();
        merge_codex_defaults(delegation, &defaults).map_err(refuse)?;
    }
    let preset = delegation["preset"]
        .as_str()
        .ok_or_else(|| refuse("invalid_preset"))?;
    let selected = create["body"]
        .get("provider_account_id")
        .filter(|v| !v.is_null())
        .map(|v| serde_json::from_value::<ProviderAccountId>(v.clone()))
        .transpose()
        .map_err(|error| {
            tracing::debug!(%error,"invalid delegation account");
            refuse("invalid_account")
        })?;
    let requested_runtime = delegation["runtime_machine_id"].as_str();
    let reservation = gate::reserve(state, parent, provider, preset).await?;
    let Some(reservation) = reservation else {
        // Preserve the ordinary delegation route and error ordering when
        // the policy is off or a different Provider is requested.
        let runtime = resolve_runtime(
            state,
            auth,
            parent,
            create,
            selected.as_ref(),
            requested_runtime,
        )
        .await?;
        create["body"]["runtime_machine_id"] = json!(runtime);
        return Ok(None);
    };
    let owner = &auth.principal.user_id;
    let account =
        reserved_account(state, auth, parent, (provider, preset), selected.as_ref()).await?;
    gate::check_quota(state, parent, owner, &account).await?;
    let runtime = resolve_runtime(
        state,
        auth,
        parent,
        create,
        Some(&account),
        requested_runtime,
    )
    .await?;
    create["body"]["runtime_machine_id"] = json!(runtime);
    create["body"]["provider_account_id"] = json!(account);
    Ok(Some(reservation))
}

/// Capture request metadata before dispatch consumes the delegation setting.
pub(super) fn shadow_intent(setting: &Value, create: &Value) -> (Value, Value) {
    let mut intent = setting["routing"].as_object().cloned().unwrap_or_default();
    intent.entry("role").or_insert(json!("implementer"));
    if create["body"]["cwd"].is_string() {
        intent.insert("workspace".into(), create["body"]["cwd"].clone());
    }
    let mut paths = intent
        .get("paths")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    paths.extend(setting["owns"].as_array().into_iter().flatten().cloned());
    paths.sort_by_key(Value::to_string);
    paths.dedup();
    intent.insert("paths".into(), json!(paths));
    if let Some(base) = setting["base"]["commit"].as_str() {
        intent.insert("base".into(), json!(base));
    }
    let (provider, preset) = setting["preset"]
        .as_str()
        .and_then(|v| v.split_once('/'))
        .unwrap_or_default();
    if setting["selection"] != "skill_config_default" {
        intent.insert("provider".into(), json!(provider));
        intent.insert("preset".into(), json!(preset));
    }
    (
        Value::Object(intent),
        json!({"provider":provider,"preset":preset}),
    )
}

pub(super) fn record_shadow(
    state: &std::sync::Arc<AppState>,
    parent: &SessionMeta,
    result: &Value,
    shadow: Option<(Value, Value)>,
) {
    if let Some((intent, live)) = shadow
        && result["http_status"]
            .as_u64()
            .is_some_and(|v| (200..300).contains(&v))
        && let Some(id) = result["result"]["session_id"].as_str()
    {
        web::managed_calls::shadow_route(state, parent, id, "delegation", intent, live);
    }
}

/// Resolve the runtime after admission so a replay does not depend on today's
/// inventory. Dispatch rechecks authority with the resolved placement.
async fn resolve_runtime(
    state: &AppState,
    auth: &web::AuthenticatedProductRequest,
    parent: &SessionMeta,
    create: &Value,
    account: Option<&ProviderAccountId>,
    requested_runtime: Option<&str>,
) -> Result<String, Value> {
    resolve_runtime_match(
        state,
        auth,
        parent,
        create,
        account,
        None,
        requested_runtime,
    )
    .await
    .map(|(runtime, _)| runtime)
}

/// Delegation is always agent-initiated; refuse a `deny` Account before any
/// placement, session row or worker exists. Unresolvable accounts keep their
/// existing refusals.
async fn refuse_denied_account(
    state: &AppState,
    auth: &web::AuthenticatedProductRequest,
    provider: &str,
    account: Option<&ProviderAccountId>,
) -> Result<(), Value> {
    use super::super::super::provider_accounts;
    let owner = &auth.principal.user_id;
    let named = match account {
        Some(account) => Some(account.clone()),
        None => provider_accounts::resolve_for_create(&state.accounts, owner, provider, None)
            .await
            .ok(),
    };
    let Some(named) = named else { return Ok(()) };
    let caller = web::agents::CallerKind::AgentInitiated;
    web::agents::agent_initiated_allowed(&state.accounts, owner, provider, &named, caller)
        .await
        .map_err(|refusal| {
            json!({
                "status": "rejected",
                "error": refusal.code,
                "account": refusal.account_label,
                "message": refusal.message(),
            })
        })
}

async fn resolve_runtime_match(
    state: &AppState,
    auth: &web::AuthenticatedProductRequest,
    parent: &SessionMeta,
    create: &Value,
    account: Option<&ProviderAccountId>,
    candidate: Option<&crate::store::preferences::skills::Candidate>,
    requested_runtime: Option<&str>,
) -> Result<(String, String), Value> {
    use super::super::super::provider_accounts;
    let body = &create["body"];
    let provider = body["provider"]
        .as_str()
        .ok_or_else(|| refuse("invalid_preset"))?;
    refuse_denied_account(state, auth, provider, account).await?;
    let target = body["machine_id"]
        .as_str()
        .ok_or_else(|| refuse("unknown_machine"))?;
    let store = state.store.as_ref().ok_or_else(|| refuse("unavailable"))?;
    let machines = store
        .list_machines()
        .await
        .map_err(|_| refuse("unavailable"))?;
    let selected = machines
        .iter()
        .find(|entry| entry.id == target && !entry.revoked)
        .ok_or_else(|| refuse("unknown_machine"))?;
    let workspaces: Vec<crate::machine_protocol::MachineWorkspace> =
        serde_json::from_value(selected.inventory["workspaces"].clone()).unwrap_or_default();
    if let Some(refusal) = validate_choice(
        body["cwd"].as_str(),
        workspaces.into_iter().map(|workspace| workspace.id),
        "unknown_workspace",
        "Choose an advertised workspace id on the selected execution Machine.",
    ) {
        return Err(refusal);
    }
    let owner = &auth.principal.user_id;
    let resolved;
    let account = match account {
        Some(account) => account,
        None => {
            resolved =
                provider_accounts::resolve_for_create(&state.accounts, owner, provider, None)
                    .await
                    .map_err(refuse)?;
            &resolved
        }
    };
    let policy = state.project_placement.snapshot();
    let colocated = execution_machine(parent)
        .is_some_and(|machine| state.colocated_machines.contains(&machine));
    let mut enrolled: Vec<_> = machines
        .iter()
        .filter(|row| !row.revoked)
        .map(|row| row.id.as_str())
        .collect();
    enrolled.sort_unstable();
    let candidates = delegation_runtime_candidates(
        requested_runtime,
        state.supervisor.preferred_runtime_machines(provider),
        target,
        &parent.machine_id,
        policy.default_runtime_machine_id.as_deref(),
        colocated,
        &enrolled,
    )?;
    let executor = tokio::sync::OnceCell::new();
    let (policy, machines, account, executor) = (&policy, &machines, account, &executor);
    let requires_bound_execution =
        web::mcp_bindings::defaults::requires_bound_execution(&state.hub, parent)
            .map_err(refuse)?;
    select_runtime_match(
        candidates.into_iter(),
        body["preset"].as_str(),
        candidate.is_some(),
        move |runtime| async move {
            if !policy.allows(runtime, target)
                || !state.supervisor.runtime_allowed(provider, runtime)
            {
                return Err("placement_not_allowed");
            }
            let machine = machines
                .iter()
                .find(|entry| entry.id == runtime && !entry.revoked)
                .ok_or("runtime_not_enrolled")?;
            if state
                .plugin_lifecycle_fences
                .read()
                .contains_key(&(runtime.to_owned(), provider.to_owned()))
            {
                return Err("provider_changing");
            }
            if !state.runtime_router.connected(target) || !state.runtime_router.connected(runtime) {
                return Err("machine_disconnected");
            }
            let capacity: crate::machine_protocol::MachineCapacity =
                serde_json::from_value(machine.inventory["capacity"].clone()).unwrap_or_default();
            if capacity.draining {
                return Err("runtime_draining");
            }
            let plugins = web::execution::sessions::providers(machine);
            if !plugins.iter().any(|plugin| plugin.plugin_id == provider) {
                return Err("provider_not_installed");
            }
            let generation = provider_accounts::registration::generation(
                &state.accounts,
                &plugins,
                provider,
                owner,
                account,
                runtime,
            )
            .await
            .map_err(|_| "provider_unavailable")?;
            if runtime != target {
                let execution = executor
                    .get_or_init(|| web::execution::sessions::executor(state, target))
                    .await;
                if !execution.as_ref().is_ok_and(|execution| {
                    web::execution::sessions::accepts(&generation.behavior, execution)
                }) {
                    return Err("executor_incompatible");
                }
            }
            let package = state
                .provider_catalog
                .package(provider, &generation.version, &generation.digest)
                .ok_or("provider_unavailable")?;
            let (version, digest) = (&generation.version, &generation.digest);
            let mounts = web::mcp_bindings::local_generation_support;
            let local = mounts(state, runtime, provider, version, digest).is_ok();
            if !mcp_runtime_allowed(
                requires_bound_execution,
                colocated,
                local,
                provider,
                runtime,
                target,
            ) {
                return Err("mcp_bindings_require_bound_execution");
            }
            runtime_presets(&package, provider, runtime, target, candidate)
        },
        |runtime| runtime_full(state, machines, runtime),
    )
    .await
}

fn runtime_presets(
    package: &cowboy_provider_sdk::ProviderPackage,
    provider: &str,
    runtime: &str,
    target: &str,
    candidate: Option<&crate::store::preferences::skills::Candidate>,
) -> Result<Vec<String>, &'static str> {
    package
        .manifest
        .runtime
        .check_execution_target(runtime, Some(target))?;
    if runtime == target
        && web::colocated_preparation::refuses_colocated_provider(provider, runtime)
    {
        return Err("execution_target_required");
    }
    Ok(package
        .manifest
        .configuration
        .presets
        .iter()
        .filter(|preset| candidate.is_none_or(|row| candidate_matches(row, provider, preset)))
        .map(|preset| format!("{provider}/{}", preset.id))
        .collect())
}

fn candidate_matches(
    candidate: &crate::store::preferences::skills::Candidate,
    provider: &str,
    preset: &cowboy_provider_sdk::ConfigurationPreset,
) -> bool {
    let Some(model) = preset.values.get("model") else {
        return false;
    };
    let model = model.split('[').next().unwrap_or(model);
    let model = model.rsplit('/').next().unwrap_or(model);
    let family = candidate.family.as_str();
    let matches = match family {
        "sol" | "astra" => model.starts_with("gpt-") && model.ends_with(&format!("-{family}")),
        "gemini-helium" | "gemini-neon" | "gemini-hydrogen" => {
            model.starts_with("gemini-") && model.ends_with(family.trim_start_matches("gemini"))
        }
        "opus" | "sonnet" | "fable" => {
            model == family || model.starts_with(&format!("claude-{family}-"))
        }
        _ => false,
    };
    let effort = ["reasoning_effort", "effort", "thought_level"]
        .iter()
        .find_map(|key| preset.values.get(*key))
        .map(String::as_str)
        .unwrap_or("default");
    // Owner priorities never auto-select a restricted Astra effort.
    matches
        && candidate.matches(provider, family, effort)
        && !web::codex_models::restricted_effort(model, effort)
}

/// Probe owner-configured candidates in priority order without admitting or
/// reserving an operation. The normal admission path rechecks the winner.
pub(super) async fn default_preset(
    state: &Arc<AppState>,
    auth: &web::AuthenticatedProductRequest,
    parent: &SessionMeta,
    input: &Value,
) -> Result<String, ActionError> {
    let request: Delegate = serde_json::from_value(input.clone()).map_err(ActionError::from)?;
    request
        .routing()
        .validate(request.risk.as_deref(), request.reason.as_deref())
        .map_err(ActionError::argument)?;
    let config = web::cowboy_skills::read_owner(state, &auth.principal.user_id)
        .await?
        .delegation
        .unwrap_or_default();
    let own_machine = execution_machine(parent).ok_or("machine_scope_denied")?;
    let target = input["machine_id"].as_str().unwrap_or(&own_machine);
    if target != own_machine && !state.colocated_machines.contains(&own_machine) {
        return Err("machine_scope_denied".into());
    }
    let bound_workspace = parent.execution_binding.as_ref().and_then(|binding| {
        if binding.is_colocated() {
            binding.colocated().map(|colocated| colocated.workspace.id)
        } else {
            binding.decode().ok().map(|binding| binding.workspace.id)
        }
    });
    let cwd = input["cwd"]
        .as_str()
        .or(bound_workspace.as_deref())
        .or(parent.workspace_id.as_deref());
    let requested_runtime = request.runtime_machine_id.as_deref();
    first_runnable_standard(&config, |row| {
        let probe = json!({"body":{"provider":row.provider,"machine_id":target,"cwd":cwd}});
        async move {
            resolve_runtime_match(
                state,
                auth,
                parent,
                &probe,
                None,
                Some(&row),
                requested_runtime,
            )
            .await
            .ok()
            .map(|(_, preset)| preset)
        }
    })
    .await
    .ok_or_else(|| "invalid_preset".into())
}

async fn first_runnable_standard<F: std::future::Future<Output = Option<String>>>(
    config: &crate::store::preferences::skills::DelegationSkillConfig,
    mut probe: impl FnMut(crate::store::preferences::skills::Candidate) -> F,
) -> Option<String> {
    for row in &config.executors.standard {
        if let Some(preset) = probe(row.clone()).await {
            return Some(preset);
        }
    }
    // Stored priorities naming only retired families (Codex `sol`) fall back
    // to Codex's routed default, GPT-6.3-Astra Medium.
    let fallback = crate::store::preferences::skills::Candidate {
        provider: "codex".into(),
        family: "astra".into(),
        effort: "medium".into(),
    };
    let names_retired = config
        .executors
        .standard
        .iter()
        .any(|row| row.provider == "codex" && row.family == "sol");
    if !names_retired || config.executors.standard.contains(&fallback) {
        return None;
    }
    probe(fallback).await
}

/// Whether an enrolled runtime Machine already holds its session capacity.
fn runtime_full(state: &AppState, machines: &[crate::store::MachineRecord], runtime: &str) -> bool {
    machines.iter().any(|machine| {
        machine.id == runtime
            && !machine.revoked
            && web::session_reclaim::at_capacity(state, machine)
    })
}

fn refuse(code: &str) -> Value {
    json!({"status":"rejected","error":code})
}

/// Inherited MCP bindings need a place that mounts them: a split execution
/// environment, Antigravity's colocated direct-native session, or a Machine
/// and Provider generation that mount them in a `local` session.
pub(super) fn mcp_runtime_allowed(
    requires_bound_execution: bool,
    colocated: bool,
    local: bool,
    provider: &str,
    runtime: &str,
    target: &str,
) -> bool {
    !requires_bound_execution
        || runtime != target
        || local
        || (colocated && provider == "antigravity")
}

fn delegation_runtime_candidates<'a>(
    requested: Option<&'a str>,
    preferred: &'a [String],
    target: &'a str,
    parent: &'a str,
    default: Option<&'a str>,
    colocated: bool,
    enrolled: &'a [&'a str],
) -> Result<Vec<&'a str>, Value> {
    if let Some(requested) = requested {
        if !colocated && requested != target && requested != parent {
            return Err(refuse("machine_scope_denied"));
        }
        return Ok(vec![requested]);
    }
    Ok(runtime_candidates(preferred, target, parent, default, colocated, enrolled).collect())
}

fn runtime_candidates<'a>(
    preferred: &'a [String],
    target: &'a str,
    parent: &'a str,
    default: Option<&'a str>,
    colocated: bool,
    enrolled: &'a [&'a str],
) -> impl Iterator<Item = &'a str> {
    let mut seen = std::collections::HashSet::new();
    crate::project_placement::automatic_runtime_order(preferred, target, Some(parent))
        .into_iter()
        .chain([Some(target), default].into_iter().flatten())
        .chain(enrolled.iter().copied())
        // A remote caller can only place a session on its own execution Machine
        // and use that Machine or its current runtime for the Provider.
        .filter(move |runtime| {
            (colocated || *runtime == target || *runtime == parent) && seen.insert(*runtime)
        })
}

#[cfg(test)]
async fn select_runtime<'a, Probe>(
    candidates: impl Iterator<Item = &'a str> + Send,
    requested: Option<&str>,
    presets_for: impl FnMut(&'a str) -> Probe + Send,
    full: impl Fn(&str) -> bool + Send,
) -> Result<String, Value>
where
    Probe: std::future::Future<Output = Result<Vec<String>, &'static str>> + Send,
{
    select_runtime_match(candidates, requested, false, presets_for, full)
        .await
        .map(|(runtime, _)| runtime)
}

/// The first candidate offering the preset (any matching preset when `any`),
/// skipping one at its session capacity while another eligible runtime has room.
async fn select_runtime_match<'a, Probe>(
    candidates: impl Iterator<Item = &'a str> + Send,
    requested: Option<&str>,
    any: bool,
    mut presets_for: impl FnMut(&'a str) -> Probe + Send,
    full: impl Fn(&str) -> bool + Send,
) -> Result<(String, String), Value>
where
    Probe: std::future::Future<Output = Result<Vec<String>, &'static str>> + Send,
{
    let mut valid_ids = std::collections::BTreeSet::new();
    let mut reasons = std::collections::BTreeSet::new();
    let mut full_fallback = None;
    let skipped = |candidate: &str, reason: &str| {
        tracing::info!(
            preset = requested.unwrap_or_default(),
            candidate,
            reason,
            "delegation runtime candidate skipped"
        );
    };
    for runtime in candidates {
        match presets_for(runtime).await {
            Ok(ids) => {
                if let Some(id) = ids.iter().find(|id| any || Some(id.as_str()) == requested) {
                    if full(runtime) {
                        skipped(runtime, "full");
                        full_fallback.get_or_insert((runtime, id.clone()));
                        continue;
                    }
                    return Ok((runtime.to_owned(), id.clone()));
                }
                skipped(runtime, "preset_not_installed");
                valid_ids.extend(ids);
                reasons.insert("preset_not_installed");
            }
            Err(reason) => {
                skipped(runtime, reason);
                reasons.insert(reason);
            }
        }
    }
    if let Some((runtime, id)) = full_fallback {
        return Ok((runtime.to_owned(), id));
    }
    if reasons.contains("execution_target_required") && valid_ids.is_empty() {
        return Err(refuse("execution_target_required"));
    }
    Err(json!({"status":"rejected","error":"preset_unavailable",
        "message":"No eligible runtime offers this preset for the execution Machine.",
        "valid_ids":valid_ids,"reasons":reasons}))
}

fn validate_choice(
    requested: Option<&str>,
    available: impl IntoIterator<Item = String>,
    code: &str,
    message: &str,
) -> Option<Value> {
    let valid_ids: Vec<_> = available.into_iter().collect();
    (!valid_ids.iter().any(|id| Some(id.as_str()) == requested))
        .then(|| json!({"status":"rejected","error":code,"message":message,"valid_ids":valid_ids}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cowboy_provider_sdk as provider_sdk;

    #[tokio::test]
    async fn reserved_delegation_refuses_a_denied_account_before_quota_or_placement() {
        use web::capability_exposure::test_support::{Fixture, OWNER_ID};
        let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
        let state = &fixture.state;
        let parent = fixture.add("parent", "codex", false).await;
        let account = web::agents::tests_support::deny_account(state).await;
        let auth = web::AuthenticatedProductRequest {
            principal: crate::product_auth::ProductPrincipal {
                user_id: OWNER_ID.into(),
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            caller: crate::prompt_origin::RequestCaller::agent("parent"),
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        let refused = reserved_account(
            state,
            &auth,
            &parent,
            ("codex", "codex/astra-6-3-medium"),
            Some(&account),
        )
        .await
        .unwrap_err();
        assert_eq!(refused["status"], "rejected");
        assert_eq!(refused["error"], "agent_initiated_use_denied");
        assert_eq!(refused["account"], "OpenAI API");
        assert!(
            refused["message"]
                .as_str()
                .is_some_and(|message| message.contains("OpenAI API")),
            "{refused}"
        );
    }

    #[tokio::test]
    async fn delegation_refuses_an_owner_started_only_account_before_placement() {
        use web::capability_exposure::test_support::{Fixture, OWNER_ID};
        let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
        let state = &fixture.state;
        let parent = fixture.add("parent", "codex", false).await;
        let store = state.store.as_ref().unwrap();
        let account = web::agents::tests_support::deny_account(state).await;
        let auth = web::AuthenticatedProductRequest {
            principal: crate::product_auth::ProductPrincipal {
                user_id: OWNER_ID.into(),
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            caller: crate::prompt_origin::RequestCaller::agent("parent"),
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        let create = json!({"body":{"provider":"codex","preset":"codex/astra-6-3-medium",
            "machine_id":"nowhere","cwd":"cowboy"}});
        // Refused ahead of the placement lookups (the Machine does not exist).
        let refused =
            resolve_runtime_match(state, &auth, &parent, &create, Some(&account), None, None)
                .await
                .unwrap_err();
        assert_eq!(refused["status"], "rejected");
        assert_eq!(refused["error"], "agent_initiated_use_denied");
        assert_eq!(refused["account"], "OpenAI API");
        assert!(
            refused["message"]
                .as_str()
                .is_some_and(|message| message.contains("OpenAI API")),
            "{refused}"
        );
        // The owner's allow moves the refusal on to ordinary placement.
        store
            .mutate_provider_accounts(
                OWNER_ID,
                "allow",
                &crate::store::provider_accounts::Mutation {
                    expected_revision: store.provider_accounts(OWNER_ID).await.unwrap().revision,
                    change: crate::store::provider_accounts::Change::SetAgentInitiatedUse {
                        id: account.clone(),
                        value: crate::store::provider_accounts::agent_use::AgentInitiatedUse::Allow,
                    },
                },
            )
            .await
            .unwrap();
        let next =
            resolve_runtime_match(state, &auth, &parent, &create, Some(&account), None, None)
                .await
                .unwrap_err();
        assert_eq!(next, refuse("unknown_machine"));
    }

    #[tokio::test]
    async fn delegation_enforces_matrix_pi_account_policy_defaults_and_toggles() {
        use crate::store::provider_accounts::agent_use::AgentInitiatedUse::{Allow, Deny};
        use crate::store::provider_accounts::{Change, Mutation};
        use web::capability_exposure::test_support::{Fixture, OWNER_ID};
        let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
        let state = &fixture.state;
        let report = crate::config::check_text(
            crate::config::Scope::Service,
            "schema = 1\n[accounts]\nnative_claude_sessions = true\n",
            None,
        );
        state.service_config.reload(&report).unwrap();
        let parent = fixture.add("parent", "codex", false).await;
        let store = state.store.as_ref().unwrap();
        let auth = web::AuthenticatedProductRequest {
            principal: crate::product_auth::ProductPrincipal {
                user_id: OWNER_ID.into(),
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            caller: crate::prompt_origin::RequestCaller::agent("parent"),
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        for (provider, raw, preset, default_allowed) in [
            (
                "matrix-pi-gemini",
                include_str!("../../../../../../plugins/matrix-pi-gemini/provider.json"),
                "matrix-pi-gemini/gemini-neon-high",
                true,
            ),
            (
                "matrix-pi-openai",
                include_str!("../../../../../../plugins/matrix-pi-openai/provider.json"),
                "matrix-pi-openai/gpt-6-2-sol-medium",
                false,
            ),
        ] {
            let source: provider_sdk::StandardProviderSource = serde_json::from_str(raw).unwrap();
            let package = provider_sdk::build_package(source.compile().unwrap()).unwrap();
            state.provider_catalog.install_fixture_package(package);
            let rev = store.provider_accounts(OWNER_ID).await.unwrap().revision;
            web::provider_accounts::update_value(
                &state.accounts,
                OWNER_ID,
                &format!("create-{provider}"),
                &Mutation {
                    expected_revision: rev,
                    change: Change::Create {
                        provider_id: provider.into(),
                        label: format!("{provider} personal"),
                    },
                },
            )
            .await
            .unwrap();
            let registry = store.provider_accounts(OWNER_ID).await.unwrap();
            let account = registry
                .accounts
                .iter()
                .find(|a| a.provider_id == provider)
                .unwrap()
                .id
                .clone();
            web::provider_accounts::update_value(
                &state.accounts,
                OWNER_ID,
                &format!("default-{provider}"),
                &Mutation {
                    expected_revision: registry.revision,
                    change: Change::SetDefault {
                        provider_id: provider.into(),
                        id: account.clone(),
                    },
                },
            )
            .await
            .unwrap();
            let create = json!({"body":{"provider":provider,"preset":preset,
                "machine_id":"nowhere","cwd":"project"}});
            let check = |expected_allowed: bool| {
                let create = create.clone();
                let auth = auth.clone();
                let parent = parent.clone();
                let account = account.clone();
                async move {
                    for selected in [None, Some(&account)] {
                        let err = resolve_runtime_match(
                            state, &auth, &parent, &create, selected, None, None,
                        )
                        .await
                        .unwrap_err();
                        if expected_allowed {
                            assert_eq!(err, refuse("unknown_machine"), "{provider}");
                        } else {
                            assert_eq!(err["error"], "agent_initiated_use_denied", "{provider}");
                        }
                    }
                }
            };
            check(default_allowed).await;
            let toggled = if default_allowed { Deny } else { Allow };
            let rev = store.provider_accounts(OWNER_ID).await.unwrap().revision;
            web::provider_accounts::update_value(
                &state.accounts,
                OWNER_ID,
                &format!("toggle-1-{provider}"),
                &Mutation {
                    expected_revision: rev,
                    change: Change::SetAgentInitiatedUse {
                        id: account.clone(),
                        value: toggled,
                    },
                },
            )
            .await
            .unwrap();
            check(!default_allowed).await;
            let rev = store.provider_accounts(OWNER_ID).await.unwrap().revision;
            web::provider_accounts::update_value(
                &state.accounts,
                OWNER_ID,
                &format!("toggle-2-{provider}"),
                &Mutation {
                    expected_revision: rev,
                    change: Change::SetAgentInitiatedUse {
                        id: account.clone(),
                        value: if default_allowed { Allow } else { Deny },
                    },
                },
            )
            .await
            .unwrap();
            check(default_allowed).await;
        }
    }

    #[tokio::test]
    async fn split_only_provider_skips_colocated_runtime_and_requires_an_alternative() {
        let source: provider_sdk::StandardProviderSource = serde_json::from_str(include_str!(
            "../../../../../../plugins/matrix-pi-anthropic/provider.json"
        ))
        .unwrap();
        let package = provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let probe = |runtime| {
            std::future::ready(runtime_presets(
                &package,
                "matrix-pi-anthropic",
                runtime,
                "hawk",
                None,
            ))
        };
        let preset = Some("matrix-pi-anthropic/opus-medium");
        assert_eq!(
            select_runtime(["hawk", "ovh"].into_iter(), preset, probe, |_| false)
                .await
                .unwrap(),
            "ovh"
        );
        assert_eq!(
            select_runtime(["hawk"].into_iter(), preset, probe, |_| false)
                .await
                .unwrap_err(),
            refuse("execution_target_required")
        );
    }

    #[tokio::test]
    async fn ovh_colocated_matrix_pi_gemini_skips_ovh_and_selects_hawk() {
        let source: provider_sdk::StandardProviderSource = serde_json::from_str(include_str!(
            "../../../../../../plugins/matrix-pi-gemini/provider.json"
        ))
        .unwrap();
        let package = provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let preset = Some("matrix-pi-gemini/gemini-neon-high");
        for provider in ["matrix-pi-gemini", "matrix-pi.google"] {
            let probe_ovh_target = |runtime| {
                std::future::ready(runtime_presets(&package, provider, runtime, "ovh", None))
            };
            let target_preset = format!("{provider}/gemini-neon-high");
            assert_eq!(
                select_runtime(
                    ["ovh", "hawk"].into_iter(),
                    Some(target_preset.as_str()),
                    probe_ovh_target,
                    |_| false,
                )
                .await
                .unwrap(),
                "hawk"
            );
            assert_eq!(
                select_runtime(
                    ["ovh"].into_iter(),
                    Some(target_preset.as_str()),
                    probe_ovh_target,
                    |_| false,
                )
                .await
                .unwrap_err(),
                refuse("execution_target_required")
            );
        }
        // Split execution on OVH targeting Hawk stays eligible.
        let probe_hawk_target = |runtime| {
            std::future::ready(runtime_presets(
                &package,
                "matrix-pi-gemini",
                runtime,
                "hawk",
                None,
            ))
        };
        assert_eq!(
            select_runtime(
                ["ovh", "hawk"].into_iter(),
                preset,
                probe_hawk_target,
                |_| false
            )
            .await
            .unwrap(),
            "ovh"
        );
    }

    #[tokio::test]
    async fn delegate_prefers_local_codex_and_can_reuse_split_claude_runtime() {
        for default in [None, Some("elsewhere")] {
            for (provider, preset, expected) in [
                ("codex", "codex/sol-max", "hawk"),
                ("claude-code", "claude-code/opus-high", "ovh"),
            ] {
                let candidates = runtime_candidates(
                    &[],
                    "hawk",
                    "ovh",
                    default,
                    true,
                    &["elsewhere", "hawk", "ovh"],
                );
                let runtime = select_runtime(
                    candidates,
                    Some(preset),
                    |machine| async move {
                        match (provider, machine) {
                            ("codex", "hawk") | ("claude-code", "ovh") => {
                                Ok(vec![preset.to_owned()])
                            }
                            _ => Err("provider_not_installed"),
                        }
                    },
                    |_| false,
                )
                .await
                .unwrap();
                assert_eq!(runtime, expected);
            }
        }
    }

    #[tokio::test]
    async fn delegate_tries_other_enrolled_machines_and_returns_definite_reasons() {
        let candidates = || {
            runtime_candidates(
                &[],
                "hawk",
                "ovh",
                Some("default"),
                true,
                &["hawk", "ovh", "spare"],
            )
        };
        let available = |machine| async move {
            match machine {
                "hawk" => Err("placement_not_allowed"),
                "ovh" => Err("runtime_draining"),
                "default" => Err("machine_disconnected"),
                _ => Ok(vec!["codex/sol-max".into()]),
            }
        };
        assert_eq!(
            select_runtime(candidates(), Some("codex/sol-max"), available, |_| false)
                .await
                .unwrap(),
            "spare"
        );
        let refusal = select_runtime(
            candidates(),
            Some("codex/sol-max"),
            |machine| async move {
                if machine == "spare" {
                    Err("executor_incompatible")
                } else {
                    available(machine).await
                }
            },
            |_| false,
        )
        .await
        .unwrap_err();
        assert_eq!(refusal["status"], "rejected");
        assert_eq!(refusal["error"], "preset_unavailable");
        assert_eq!(
            refusal["reasons"],
            json!([
                "executor_incompatible",
                "machine_disconnected",
                "placement_not_allowed",
                "runtime_draining"
            ])
        );
        assert_eq!(
            runtime_candidates(
                &[],
                "hawk",
                "ovh",
                Some("default"),
                false,
                &["spare", "hawk"]
            )
            .collect::<Vec<_>>(),
            ["ovh", "hawk"]
        );
    }

    #[tokio::test]
    async fn delegate_prefers_parent_then_ready_provider_runtime() {
        let preferences = crate::project_placement::RuntimePreferences::parse(&[
            "codex=ovh".into(),
            "claude-code=ovh".into(),
            "antigravity=hawk".into(),
        ])
        .unwrap();
        let enrolled = ["falcon", "hawk", "ovh"];
        for (provider, target, parent, failure, expected) in [
            ("codex", "hawk", "hawk", None, "hawk"),
            ("codex", "hawk", "ovh", None, "ovh"),
            (
                "codex",
                "hawk",
                "falcon",
                Some("machine_disconnected"),
                "ovh",
            ),
            (
                "claude-code",
                "hawk",
                "hawk",
                Some("placement_not_allowed"),
                "ovh",
            ),
            ("antigravity", "falcon", "ovh", None, "ovh"),
            (
                "antigravity",
                "falcon",
                "falcon",
                Some("provider_not_installed"),
                "hawk",
            ),
        ] {
            let candidates = runtime_candidates(
                preferences.preferred(provider),
                target,
                parent,
                Some("ovh"),
                true,
                &enrolled,
            );
            let runtime = select_runtime(
                candidates,
                Some("preset"),
                |machine| async move {
                    match failure {
                        Some(reason) if machine == parent => Err(reason),
                        _ => Ok(vec!["preset".into()]),
                    }
                },
                |_| false,
            )
            .await
            .unwrap();
            assert_eq!(runtime, expected, "{provider}:{target}:{parent}");
        }
    }

    #[tokio::test]
    async fn delegate_placement_tokens_and_capacity_order_candidates() {
        let preferences = crate::project_placement::RuntimePreferences::parse(&[
            "codex=@execution".into(),
            "codex=ovh".into(),
            "antigravity=@parent".into(),
            "antigravity=@execution".into(),
        ])
        .unwrap();
        let enrolled = ["falcon", "hawk", "ovh"];
        // A Claude planner on OVH: the Codex child goes native on the project
        // Machine, not onto its parent's runtime.
        assert_eq!(
            runtime_candidates(
                preferences.preferred("codex"),
                "falcon",
                "ovh",
                Some("hawk"),
                true,
                &enrolled
            )
            .collect::<Vec<_>>(),
            ["falcon", "ovh", "hawk"]
        );
        assert_eq!(
            runtime_candidates(
                preferences.preferred("antigravity"),
                "falcon",
                "ovh",
                None,
                true,
                &enrolled
            )
            .collect::<Vec<_>>(),
            ["ovh", "falcon", "hawk"]
        );
        for (full, expected) in [
            (&[][..], "falcon"),
            (&["falcon"][..], "ovh"),
            (&["falcon", "ovh", "hawk"][..], "falcon"),
        ] {
            let candidates = runtime_candidates(
                preferences.preferred("codex"),
                "falcon",
                "ovh",
                None,
                true,
                &enrolled,
            );
            let runtime = select_runtime(
                candidates,
                Some("preset"),
                |_| async { Ok(vec!["preset".into()]) },
                |machine| full.contains(&machine),
            )
            .await
            .unwrap();
            assert_eq!(runtime, expected, "{full:?}");
        }
    }

    #[tokio::test]
    async fn delegate_wildcard_preference_prefers_the_project_machine() {
        let preferences = crate::project_placement::RuntimePreferences::parse(&[
            "*=@execution".into(),
            "*=ovh".into(),
            "codex-deepseek=falcon".into(),
        ])
        .unwrap();
        let enrolled = ["falcon", "hawk", "ovh"];
        for (provider, failure, expected) in [
            ("codex", None, "hawk"),
            ("codex", Some("provider_changing"), "ovh"),
            ("claude-code", Some("placement_not_allowed"), "ovh"),
            // Its own token-free list replaces `*`, so the parent leads.
            ("codex-deepseek", None, "ovh"),
            ("codex-deepseek", Some("unused"), "ovh"),
        ] {
            let candidates = runtime_candidates(
                preferences.preferred(provider),
                "hawk",
                "ovh",
                None,
                true,
                &enrolled,
            );
            let runtime = select_runtime(
                candidates,
                Some("preset"),
                |machine| async move {
                    match failure {
                        Some(reason) if machine == "hawk" => Err(reason),
                        _ => Ok(vec!["preset".into()]),
                    }
                },
                |_| false,
            )
            .await
            .unwrap();
            assert_eq!(runtime, expected, "{provider}");
        }
    }

    #[test]
    fn delegate_preferences_keep_non_colocated_callers_within_their_machines() {
        let preferred = ["spare".into(), "ovh".into(), "hawk".into(), "ovh".into()];
        let enrolled = ["default", "hawk", "ovh", "spare", "zeta"];
        for (colocated, expected) in [
            (true, vec!["ovh", "spare", "hawk", "default", "zeta"]),
            (false, vec!["ovh", "hawk"]),
        ] {
            assert_eq!(
                runtime_candidates(
                    &preferred,
                    "hawk",
                    "ovh",
                    Some("default"),
                    colocated,
                    &enrolled,
                )
                .collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[test]
    fn delegate_choice_refusals_list_valid_ids_without_echoing_input() {
        for (code, allowed) in [
            ("unknown_workspace", "cowboy"),
            ("preset_unavailable", "codex/sol-max"),
        ] {
            let check = |requested| {
                validate_choice(
                    requested,
                    [allowed.to_owned()],
                    code,
                    "Choose an advertised id.",
                )
            };
            assert_eq!(check(Some(allowed)), None);
            assert_eq!(
                check(Some("invalid-private-value")),
                Some(json!({
                    "status":"rejected","error":code,"message":"Choose an advertised id.","valid_ids":[allowed]
                }))
            );
            assert_eq!(check(None), check(Some("invalid-private-value")));
        }
    }

    #[test]
    fn delegate_contract_v4_is_pinned() {
        assert_eq!(
            [
                crate::admin::hex_sha256(EXECUTOR_CONTRACT_V4.as_bytes()),
                crate::admin::hex_sha256(EXECUTOR_CONTRACT_V4_GOAL.as_bytes()),
            ],
            [
                "6e670ec1c626a0094dbfb24626465da101516dbb2bd45ed1a0a9b53058f827c7",
                "91fb92607f1b260d29ae34ed78e173ff0d649c07bbe71e2917ce9417aacd13ab",
            ]
        );
    }

    #[test]
    fn delegate_base_is_a_validated_literal_git_argument() {
        let sha = "a".repeat(40);
        assert_eq!(
            base_command(&json!({"commit":sha})).unwrap(),
            format!("git merge --no-edit {sha}")
        );
        assert_eq!(
            base_command(&json!({"branch":"work/feature-1"})).unwrap(),
            "git fetch origin work/feature-1 && git merge --no-edit FETCH_HEAD"
        );
        for base in [
            json!({"commit":"123"}),
            json!({"branch":"--upload-pack=malicious"}),
            json!({"branch":"work/a;echo ignored"}),
            json!({"branch":"a/../b"}),
            json!({"branch":"a.lock/b"}),
            json!({"branch":"main","commit":sha}),
        ] {
            assert_eq!(base_command(&base), Err("invalid_base"));
        }
    }

    #[test]
    fn delegate_composes_a_watched_create_with_the_verbatim_contract() {
        let hub = crate::core::Hub::new();
        let mut parent: SessionMeta = serde_json::from_value(json!({
            "id":"planner","provider":"codex","cwd":"/worktrees/planner",
            "title":"Plan","status":"running","machine_id":"hawk","workspace_id":"cowboy"
        }))
        .unwrap();
        parent.workspace_id = Some("cowboy".into());
        assert!(hub.project_persisted_session(parent.clone()));
        let actor = crate::session_folders::FolderActor::local();
        let mut input = json!({"preset":"codex/sol-max","title":"Execute","task_id":"t3",
            "brief":"The brief.","owns":["src/core.rs"],"wait_ms_before_async":500});
        let (create, setting) = Delegate::prepare(&hub, &actor, &parent, input.clone()).unwrap();
        assert_eq!(create["notify"], true);
        assert_eq!(create["wait_ms_before_async"], 500);
        assert_eq!(create["body"]["cwd"], "cowboy");
        assert_eq!(create["body"]["machine_id"], "hawk");
        let mut explicit = input.clone();
        explicit["machine_id"] = json!("hawk");
        assert_eq!(
            Delegate::prepare(&hub, &actor, &parent, explicit)
                .unwrap()
                .0,
            create
        );
        let mut without_goal = setting.clone();
        let goal = without_goal
            .as_object_mut()
            .unwrap()
            .remove("delegation_goal")
            .unwrap();
        assert_eq!(
            without_goal,
            json!({"task_id":"t3","owns":["src/core.rs"],"planner":"planner","contract":"v4","base":null,
                "preset":"codex/sol-max","goal_mode":true,"delegation_launch":{"profile":"executor_v1"}})
        );
        let goal: DelegationGoal = serde_json::from_value(goal).unwrap();
        assert!(goal.valid());
        assert!(goal.objective.contains("t3: Execute"));
        assert!(goal.objective.contains("src/core.rs"));
        let mut explicit = input.clone();
        explicit["owner_requested"] = json!(true);
        let (explicit_create, explicit_setting) =
            Delegate::prepare(&hub, &actor, &parent, explicit.clone()).unwrap();
        assert_eq!(explicit_create, create);
        assert_eq!(explicit_setting, setting);
        explicit["owner_requested"] = Value::Null;
        assert_eq!(
            Delegate::prepare(&hub, &actor, &parent, explicit.clone()).unwrap(),
            (create.clone(), setting.clone())
        );
        explicit["owner_requested"] = json!("yes");
        assert_eq!(
            Delegate::prepare(&hub, &actor, &parent, explicit).map_err(|error| error.code),
            Err("invalid_argument")
        );
        let prompt = create["body"]["initial_prompt"].as_str().unwrap();
        assert_eq!(
            prompt,
            format!(
                "{EXECUTOR_CONTRACT_V4_GOAL}\n\n[Matrix delegation] task t3 from planner (\"Plan\"); owned paths: src/core.rs\n\nThe brief."
            )
        );
        input["base"] = json!({"branch":"main"});
        let (create, _) = Delegate::prepare(&hub, &actor, &parent, input.clone()).unwrap();
        let prompt = create["body"]["initial_prompt"].as_str().unwrap();
        assert_eq!(
            prompt,
            format!(
                "{EXECUTOR_CONTRACT_V4_GOAL}\n\n[Matrix delegation] task t3 from planner (\"Plan\"); owned paths: src/core.rs\n\nFirst, before anything else: git fetch origin main && git merge --no-edit FETCH_HEAD\nIf this step fails, report STATUS: blocked without resolving unrelated code.\n\nThe brief."
            )
        );
        input["task_id"] = json!("a/b");
        assert_eq!(
            Delegate::prepare(&hub, &actor, &parent, input.clone()).map_err(|error| error.code),
            Err("invalid_task_id")
        );
        input["preset"] = json!("sol-max");
        assert_eq!(
            Delegate::prepare(&hub, &actor, &parent, input).map_err(|error| error.code),
            Err("invalid_preset")
        );
    }

    #[test]
    fn candidate_matches_normalizes_vendor_prefixes_and_gemini_helium() {
        use crate::store::preferences::skills::Candidate;
        let preset =
            |model: &str, effort_key: &str, effort: &str| provider_sdk::ConfigurationPreset {
                id: "test".into(),
                name: "Test".into(),
                detail: String::new(),
                is_default: false,
                values: [
                    ("model".to_owned(), model.to_owned()),
                    (effort_key.to_owned(), effort.to_owned()),
                ]
                .into_iter()
                .collect(),
            };
        let candidate = |provider: &str, family: &str, effort: &str| Candidate {
            provider: provider.into(),
            family: family.into(),
            effort: effort.into(),
        };
        assert!(candidate_matches(
            &candidate("antigravity", "gemini-helium", "high"),
            "antigravity",
            &preset("gemini-helium", "thought_level", "high"),
        ));
        assert!(candidate_matches(
            &candidate("matrix-pi-gemini", "gemini-helium", "high"),
            "matrix-pi-gemini",
            &preset("google-ai-ultra/gemini-helium", "reasoning_effort", "high"),
        ));
        assert!(candidate_matches(
            &candidate("matrix-pi-gemini", "gemini-neon", "high"),
            "matrix-pi-gemini",
            &preset("google-ai-ultra/gemini-4-neon", "reasoning_effort", "high"),
        ));
        assert!(candidate_matches(
            &candidate("matrix-pi-gemini", "gemini-neon", "high"),
            "matrix-pi-gemini",
            &preset(
                "google-ai-ultra/gemini-4-neon[1m]",
                "reasoning_effort",
                "high"
            ),
        ));
        assert!(candidate_matches(
            &candidate("matrix-pi-openai", "sol", "medium"),
            "matrix-pi-openai",
            &preset("openai/gpt-6.2-sol", "reasoning_effort", "medium"),
        ));
        assert!(candidate_matches(
            &candidate("matrix-pi-anthropic", "opus", "high"),
            "matrix-pi-anthropic",
            &preset("anthropic/claude-opus-5-5", "reasoning_effort", "high"),
        ));
        assert!(!candidate_matches(
            &candidate("matrix-pi-gemini", "gemini-helium", "high"),
            "matrix-pi-gemini",
            &preset("google-ai-ultra/gemini-4-neon", "reasoning_effort", "high"),
        ));
        assert!(!candidate_matches(
            &candidate("matrix-pi-anthropic", "sonnet", "high"),
            "matrix-pi-anthropic",
            &preset("anthropic/claude-opus-5-5", "reasoning_effort", "high"),
        ));
    }

    #[test]
    fn delegate_prepare_handles_optional_runtime_machine_id() {
        let hub = crate::core::Hub::new();
        let mut parent: SessionMeta = serde_json::from_value(json!({
            "id":"planner","provider":"codex","cwd":"/worktrees/planner",
            "title":"Plan","status":"running","machine_id":"hawk","workspace_id":"project"
        }))
        .unwrap();
        parent.workspace_id = Some("project".into());
        assert!(hub.project_persisted_session(parent.clone()));
        let actor = crate::session_folders::FolderActor::local();
        let input = json!({
            "preset":"codex/astra-6-3-medium","title":"Execute","task_id":"t3","brief":"Work."
        });
        let (create, setting) = Delegate::prepare(&hub, &actor, &parent, input.clone()).unwrap();
        assert_eq!(create["body"]["machine_id"], "hawk");
        assert_eq!(create["body"]["runtime_machine_id"], "hawk");
        assert!(setting.get("runtime_machine_id").is_none());

        let mut explicit = input;
        explicit["runtime_machine_id"] = json!("ovh");
        let (create, setting) = Delegate::prepare(&hub, &actor, &parent, explicit).unwrap();
        assert_eq!(create["body"]["machine_id"], "hawk");
        assert_eq!(create["body"]["runtime_machine_id"], "ovh");
        assert_eq!(setting["runtime_machine_id"], "ovh");
    }

    #[tokio::test]
    async fn explicit_runtime_machine_id_is_strictly_fail_closed() {
        let enrolled = ["hawk", "ovh", "spare"];
        let preferred = ["hawk".to_owned(), "ovh".to_owned()];

        // Selects explicit "ovh" instead of falling back to preferred "hawk".
        let candidates = delegation_runtime_candidates(
            Some("ovh"),
            &preferred,
            "hawk",
            "hawk",
            Some("hawk"),
            true,
            &enrolled,
        )
        .unwrap();
        assert_eq!(candidates, vec!["ovh"]);
        assert_eq!(
            select_runtime(
                candidates.into_iter(),
                Some("codex/astra-6-3-medium"),
                |_| async { Ok(vec!["codex/astra-6-3-medium".into()]) },
                |_| false,
            )
            .await
            .unwrap(),
            "ovh"
        );

        // Fails closed when requested runtime is disallowed/missing/unavailable
        // even though another runtime ("hawk") is eligible.
        for reason in [
            "placement_not_allowed",
            "runtime_not_enrolled",
            "machine_disconnected",
        ] {
            let candidates = delegation_runtime_candidates(
                Some("ovh"),
                &preferred,
                "hawk",
                "hawk",
                Some("hawk"),
                true,
                &enrolled,
            )
            .unwrap();
            let err = select_runtime(
                candidates.into_iter(),
                Some("codex/astra-6-3-medium"),
                |runtime| async move {
                    if runtime == "ovh" {
                        Err(reason)
                    } else {
                        Ok(vec!["codex/astra-6-3-medium".into()])
                    }
                },
                |_| false,
            )
            .await
            .unwrap_err();
            assert_eq!(err["error"], "preset_unavailable");
            assert_eq!(err["reasons"], json!([reason]));
        }

        // Non-colocated parent cannot request a runtime outside {target, parent}.
        assert_eq!(
            delegation_runtime_candidates(
                Some("spare"),
                &preferred,
                "hawk",
                "ovh",
                Some("spare"),
                false,
                &enrolled,
            ),
            Err(refuse("machine_scope_denied"))
        );
        // Non-colocated parent can request its own parent or target runtime.
        assert_eq!(
            delegation_runtime_candidates(
                Some("ovh"),
                &preferred,
                "hawk",
                "ovh",
                Some("spare"),
                false,
                &enrolled,
            ),
            Ok(vec!["ovh"])
        );

        // Explicit runtime "ovh" targeting "ovh" for matrix-pi-gemini still
        // fails closed with execution_target_required.
        let source: provider_sdk::StandardProviderSource = serde_json::from_str(include_str!(
            "../../../../../../plugins/matrix-pi-gemini/provider.json"
        ))
        .unwrap();
        let package = provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let candidates = delegation_runtime_candidates(
            Some("ovh"),
            &preferred,
            "ovh",
            "ovh",
            Some("hawk"),
            true,
            &enrolled,
        )
        .unwrap();
        assert_eq!(
            select_runtime(
                candidates.into_iter(),
                Some("matrix-pi-gemini/gemini-helium-high"),
                |runtime| {
                    std::future::ready(runtime_presets(
                        &package,
                        "matrix-pi-gemini",
                        runtime,
                        "ovh",
                        None,
                    ))
                },
                |_| false,
            )
            .await
            .unwrap_err(),
            refuse("execution_target_required")
        );
    }

    #[test]
    fn delegate_selects_goal_or_one_turn_contract() {
        let hub = crate::core::Hub::new();
        let parent =
            web::capability_exposure::test_support::register(&hub, "planner", "codex", false);
        let actor = crate::session_folders::FolderActor::local();
        for (preset, goal_mode, contract) in [
            ("codex/sol-max", None, EXECUTOR_CONTRACT_V4_GOAL),
            ("codex/sol-max", Some(true), EXECUTOR_CONTRACT_V4_GOAL),
            ("codex/sol-max", Some(false), EXECUTOR_CONTRACT_V4),
            ("claude-code/opus-high", None, EXECUTOR_CONTRACT_V4),
            ("claude-code/opus-high", Some(false), EXECUTOR_CONTRACT_V4),
        ] {
            let (create, setting) = Delegate::prepare(&hub, &actor, &parent, json!({
                "preset":preset,"title":"Executor","task_id":"t","brief":"Work.","goal_mode":goal_mode,
            })).unwrap();
            let prompt = create["body"]["initial_prompt"].as_str().unwrap();
            assert!(prompt.starts_with(contract));
            assert_eq!(setting["contract"], "v4");
            assert_eq!(setting["goal_mode"], contract == EXECUTOR_CONTRACT_V4_GOAL);
        }
        // Both versions retain exactly the same terminal report and stopping rules.
        let footer = |contract: &'static str| contract.split_once("STATUS: done").unwrap().1;
        assert_eq!(
            footer(EXECUTOR_CONTRACT_V4_GOAL),
            footer(EXECUTOR_CONTRACT_V4)
        );
    }

    #[test]
    fn delegate_goal_defaults_opt_out_and_budget_validation() {
        let input = json!({"preset":"codex/sol-max","title":"Build","task_id":"t","brief":"brief"});
        let goal = |overrides: Value, provider: &str| {
            let mut value = input.clone();
            value
                .as_object_mut()
                .unwrap()
                .extend(overrides.as_object().unwrap().clone());
            let request: Delegate =
                serde_json::from_value(value).map_err(|_| "invalid_argument")?;
            request.goal(provider, "t", "src/**")
        };
        assert!(goal(json!({}), "codex").unwrap().is_some());
        for provider in ["claude-code", "antigravity", "codex-deepseek"] {
            assert_eq!(goal(json!({}), provider), Ok(None));
            assert_eq!(
                goal(json!({"goal_mode":true}), provider),
                Err("invalid_argument")
            );
        }
        assert_eq!(goal(json!({"goal_mode":false}), "codex"), Ok(None));
        assert_eq!(
            goal(json!({"goal_mode":false,"goal_token_budget":100}), "codex"),
            Err("invalid_argument")
        );
        assert_eq!(
            goal(json!({"goal_token_budget":MAX_GOAL_TOKEN_BUDGET}), "codex")
                .unwrap()
                .unwrap()
                .token_budget,
            Some(MAX_GOAL_TOKEN_BUDGET)
        );
        for invalid in [
            json!(0),
            json!(-1),
            json!(2.5),
            json!("100"),
            json!(MAX_GOAL_TOKEN_BUDGET + 1),
        ] {
            assert_eq!(
                goal(json!({"goal_token_budget":invalid}), "codex"),
                Err("invalid_argument")
            );
        }
    }

    #[test]
    fn delegation_codex_caller_overrides_and_owner_ceiling() {
        let hub = crate::core::Hub::new();
        let parent =
            web::capability_exposure::test_support::register(&hub, "planner", "codex", false);
        let actor = crate::session_folders::FolderActor::local();
        let prepare = |preset: &str, overrides: Value| {
            let mut input =
                json!({"preset":preset,"title":"Executor","task_id":"t","brief":"Work."});
            input
                .as_object_mut()
                .unwrap()
                .extend(overrides.as_object().unwrap().clone());
            Delegate::prepare(&hub, &actor, &parent, input)
                .map(|(_, setting)| setting)
                .map_err(|error| error.code)
        };
        let defaults: CodexDelegationConfig = serde_json::from_value(json!({
            "memory_recall":true,"web_search":"cached","fast_mode":true,
            "service_tier":"fast","goal_token_budget":100
        }))
        .unwrap();
        for (overrides, expected, budget) in [
            (json!({}), json!(defaults), 100),
            (
                json!({"memory_recall":false,"web_search":"live","goal_token_budget":75}),
                json!({"memory_recall":false,"web_search":"live","fast_mode":true,
                    "service_tier":"fast","goal_token_budget":75}),
                75,
            ),
        ] {
            let mut setting = prepare("codex/sol-max", overrides).unwrap();
            merge_codex_defaults(&mut setting, &defaults).unwrap();
            assert_eq!(
                setting["delegation_launch"],
                json!({"profile":"executor_v1","codex":expected})
            );
            assert_eq!(setting["delegation_goal"]["tokenBudget"], budget);
        }
        let mut beyond = prepare("codex/sol-max", json!({"goal_token_budget":101})).unwrap();
        assert_eq!(
            merge_codex_defaults(&mut beyond, &defaults),
            Err("invalid_argument")
        );
        let mut empty = prepare("codex/sol-max", json!({})).unwrap();
        merge_codex_defaults(&mut empty, &CodexDelegationConfig::default()).unwrap();
        assert_eq!(empty["delegation_launch"], json!({"profile":"executor_v1"}));
        assert!(empty["delegation_goal"].get("tokenBudget").is_none());

        for provider in ["claude-code", "claude-deepseek", "codex-deepseek"] {
            let preset = format!("{provider}/default");
            let setting = prepare(&preset, json!({})).unwrap();
            if provider == "codex-deepseek" {
                assert!(setting.get("delegation_launch").is_none());
            } else {
                assert_eq!(
                    setting["delegation_launch"],
                    json!({"profile":"executor_v1"})
                );
            }
            for overrides in [
                json!({"memory_recall":false}),
                json!({"web_search":"disabled"}),
            ] {
                assert_eq!(prepare(&preset, overrides), Err("invalid_argument"));
            }
        }
        for invalid in [
            json!({"fast_mode":true}),
            json!({"service_tier":"fast"}),
            json!({"web_search":"unknown"}),
            json!({"memory_recall":"true"}),
        ] {
            assert_eq!(prepare("codex/sol-max", invalid), Err("invalid_argument"));
        }
    }

    #[test]
    fn delegation_antigravity_requests_executor_profile_without_codex_overrides() {
        let hub = crate::core::Hub::new();
        let parent =
            web::capability_exposure::test_support::register(&hub, "planner", "codex", false);
        let actor = crate::session_folders::FolderActor::local();
        let input = json!({
            "preset":"antigravity/default","title":"Executor","task_id":"t","brief":"Work."
        });
        let (_, setting) = Delegate::prepare(&hub, &actor, &parent, input.clone()).unwrap();
        assert_eq!(
            setting["delegation_launch"],
            json!({"profile":"executor_v1"})
        );
        assert_eq!(setting["goal_mode"], false);
        assert!(setting.get("delegation_goal").is_none());

        for (key, value) in [
            ("memory_recall", json!(false)),
            ("memory_recall", json!(true)),
            ("web_search", json!("disabled")),
            ("web_search", json!("cached")),
            ("web_search", json!("live")),
        ] {
            let mut invalid = input.clone();
            invalid[key] = value;
            let error = Delegate::prepare(&hub, &actor, &parent, invalid).unwrap_err();
            assert_eq!(
                String::from(error),
                "invalid_argument: memory_recall and web_search are only valid for codex"
            );
        }
    }

    #[test]
    fn delegation_routing_metadata_is_recorded_without_changing_create() {
        let hub = crate::core::Hub::new();
        let parent: SessionMeta = serde_json::from_value(json!({
            "id":"planner","provider":"codex","cwd":"/worktrees/planner",
            "title":"Plan","status":"running","machine_id":"hawk","workspace_id":"cowboy"
        }))
        .unwrap();
        assert!(hub.project_persisted_session(parent.clone()));
        let actor = crate::session_folders::FolderActor::local();
        let mut input =
            json!({"preset":"codex/sol-max","title":"Execute","task_id":"t3","brief":"Work."});
        let (before, _) = Delegate::prepare(&hub, &actor, &parent, input.clone()).unwrap();
        let routing = json!({"role":"implementer","risk":"critical","category":"blast_radius",
            "reason":"concrete","paths":["src/lib.rs"],"traits":["rust"],"escalated_from":"sess-1","escalation_trigger":"blocked"});
        input
            .as_object_mut()
            .unwrap()
            .extend(routing.as_object().unwrap().clone());
        let (after, setting) = Delegate::prepare(&hub, &actor, &parent, input.clone()).unwrap();
        assert_eq!(before, after);
        assert_eq!(setting["routing"], routing);
        input.as_object_mut().unwrap().remove("category");
        assert!(Delegate::prepare(&hub, &actor, &parent, input).is_err());
    }

    #[tokio::test]
    async fn omitted_preset_uses_first_runnable_standard_executor() {
        let mut config = crate::store::preferences::skills::DelegationSkillConfig::default();
        let mut pi = config.executors.standard[0].clone();
        pi.provider = "matrix-pi-gemini".into();
        config.executors.standard.insert(0, pi);
        let mut tried = Vec::new();
        let preset = first_runnable_standard(&config, |row| {
            tried.push(row.provider.clone());
            std::future::ready(
                (row.provider == "antigravity").then(|| "antigravity/gemini-neon-high".to_owned()),
            )
        })
        .await;
        assert_eq!(preset.as_deref(), Some("antigravity/gemini-neon-high"));
        assert_eq!(tried, ["matrix-pi-gemini", "codex", "antigravity"]);
        assert!(
            first_runnable_standard(&config, |_| std::future::ready(None))
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn stored_sol_priorities_fall_back_to_astra_6_3_medium() {
        use crate::store::preferences::skills::{Candidate, DelegationSkillConfig};
        let row = |provider: &str, family: &str, effort: &str| Candidate {
            provider: provider.into(),
            family: family.into(),
            effort: effort.into(),
        };
        let mut config = DelegationSkillConfig::default();
        config.executors.standard = vec![row("codex", "sol", "medium")];
        let probe = |row: Candidate| {
            std::future::ready(
                (row.family == "astra" && row.effort == "medium")
                    .then(|| "codex/astra-6-3-medium".to_owned()),
            )
        };
        assert_eq!(
            first_runnable_standard(&config, probe).await.as_deref(),
            Some("codex/astra-6-3-medium")
        );
        // An owner list without Codex keeps its own choice.
        config.executors.standard = vec![row("antigravity", "gemini-neon", "high")];
        assert!(first_runnable_standard(&config, probe).await.is_none());
    }

    #[tokio::test]
    async fn delegation_admission_reads_the_owner_codex_defaults() {
        use crate::store::preferences::{PreferenceChange, PreferenceResult, SKILLS_SCOPE};
        use web::capability_exposure::test_support::{Fixture, OWNER_ID};
        let fixture = Fixture::new(Arc::new(crate::server::agent_api::Bridge)).await;
        let state = &fixture.state;
        let parent = fixture.add("planner", "codex", false).await;
        let config = json!({
            "memory_recall":true,"web_search":"cached","fast_mode":true,
            "service_tier":"fast","goal_token_budget":100
        });
        let mut defaults = crate::store::preferences::skills::defaults();
        defaults["delegation"]["codex"] = config.clone();
        assert!(matches!(
            state
                .store
                .as_ref()
                .unwrap()
                .approved_preferences_for_test(
                    OWNER_ID,
                    "owner-delegation-defaults",
                    &PreferenceChange {
                        scope: SKILLS_SCOPE.into(),
                        expected_revision: 0,
                        changes: json!({"delegation":defaults["delegation"]}),
                    }
                )
                .await
                .unwrap(),
            PreferenceResult::Applied(_)
        ));
        let auth = web::AuthenticatedProductRequest {
            principal: crate::product_auth::ProductPrincipal {
                user_id: OWNER_ID.into(),
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            caller: crate::prompt_origin::RequestCaller::agent(&parent.id),
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        let actor = web::folder_actor(state, &auth.principal);
        let make = |budget: Option<u64>| {
            Delegate::prepare(
                &state.hub,
                &actor,
                &parent,
                json!({
                    "preset":"codex/sol-max","title":"Executor","task_id":"t","brief":"Work.",
                    "goal_token_budget":budget
                }),
            )
            .unwrap()
        };
        let (mut create, mut setting) = make(Some(101));
        let refusal = admit(state, &auth, &parent, &mut create, &mut setting)
            .await
            .err()
            .unwrap();
        assert_eq!(refusal["error"], "invalid_argument");
        let (mut create, mut setting) = make(None);
        // The fixture lacks a ready workspace, so creation is refused after
        // defaults have been resolved, without any effect on the Machine.
        assert!(
            admit(state, &auth, &parent, &mut create, &mut setting)
                .await
                .is_err()
        );
        assert_eq!(setting["delegation_launch"]["codex"], config);
        assert_eq!(setting["delegation_goal"]["tokenBudget"], 100);
    }

    #[test]
    fn delegate_goal_objective_is_bounded_but_the_complete_brief_is_preserved() {
        let hub = crate::core::Hub::new();
        let parent: SessionMeta = serde_json::from_value(json!({
            "id":"planner","provider":"codex","cwd":"/worktree","title":"Plan","status":"running",
            "machine_id":"hawk","workspace_id":"cowboy"
        }))
        .unwrap();
        assert!(hub.project_persisted_session(parent.clone()));
        let actor = crate::session_folders::FolderActor::local();
        let brief = "x".repeat(64 * 1024);
        let (create, setting) = Delegate::prepare(&hub, &actor, &parent, json!({
            "preset":"codex/sol-max","task_id":"t".repeat(64),"title":"界".repeat(2000),
            "owns":["src/".to_owned() + &"界".repeat(2000)],"brief":brief,"goal_token_budget":123,
        })).unwrap();
        assert!(
            create["body"]["initial_prompt"]
                .as_str()
                .unwrap()
                .ends_with(&brief)
        );
        let goal: DelegationGoal =
            serde_json::from_value(setting["delegation_goal"].clone()).unwrap();
        assert!(goal.valid());
        assert_eq!(goal.token_budget, Some(123));
        for text in [
            "Owned paths:",
            "re-run verification",
            "commit",
            "STATUS: blocked",
            "STATUS: needs_context",
            "EVIDENCE",
        ] {
            assert!(goal.objective.contains(text), "missing contract: {text}");
        }
    }

    #[test]
    fn delegate_names_the_planners_folder_before_creation() {
        let hub = crate::core::Hub::new();
        let parent =
            web::capability_exposure::test_support::register(&hub, "planner", "codex", false);
        let actor = crate::session_folders::FolderActor {
            user_id: parent.owner_user_id.clone(),
            sees_all: false,
        };
        let input =
            json!({"preset":"codex/sol-max","title":"Executor","task_id":"t","brief":"Work."});
        let (create, _) = Delegate::prepare(&hub, &actor, &parent, input.clone()).unwrap();
        assert!(create["body"].get("folder_id").is_none());
        hub.sync_apply_as(
            &actor,
            "folders",
            "create-project".into(),
            "create",
            &json!({"id":"project","name":"Cowboy","project":"cowboy"}),
        )
        .unwrap();
        let (create, _) = Delegate::prepare(&hub, &actor, &parent, input.clone()).unwrap();
        assert_eq!(create["body"]["folder_id"], "project");
        hub.sync_apply_as(
            &actor,
            "folders",
            "create-f".into(),
            "create",
            &json!({"id":"work","name":"Work"}),
        )
        .unwrap();
        hub.sync_apply_as(
            &actor,
            "folders",
            "place-f".into(),
            "place",
            &json!({"session_ids":[parent.id],"folder":"work"}),
        )
        .unwrap();
        let (create, _) = Delegate::prepare(&hub, &actor, &parent, input.clone()).unwrap();
        assert_eq!(create["body"]["folder_id"], "work");
        hub.sync_apply_as(
            &actor,
            "folders",
            "place-global".into(),
            "place",
            &json!({"session_ids":[parent.id],"folder":null}),
        )
        .unwrap();
        let (create, _) = Delegate::prepare(&hub, &actor, &parent, input).unwrap();
        assert_eq!(create["body"]["folder_id"], "");
    }
}
