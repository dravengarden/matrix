//! Session capability defaults, owner overrides, and fixed native guidance.
//! Runtime and Machine readiness stay with each capability's caller.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Extension, Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{AppState, AuthenticatedProductRequest, session_is_visible};
use crate::config::{Config, Key, Patterns, schema};
use crate::core::{Hub, SessionMeta, settings_keys::SESSION_CAPABILITIES_PREFIX};
use crate::prompt_origin::RequestCaller;

const SCHEMA: u16 = 1;
const WIDENING_DENIED: &str = "tools_widening_denied";
static WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
// Inheritance publishes its revision-zero document through the Hub's FIFO
// writer. Serialize that projection with the CAS reader and cache commit.
static PROJECTION: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    Remote,
    Native,
}

impl RunMode {
    pub fn of(meta: &SessionMeta) -> Self {
        if meta
            .execution_binding
            .as_ref()
            .is_some_and(|binding| !binding.is_colocated())
        {
            Self::Remote
        } else {
            Self::Native
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Remote => "remote",
            Self::Native => "native",
        }
    }
}

/// Background commands compensate only for Antigravity's split execution.
/// Neither broad Service selectors nor inherited overrides can widen this.
pub fn commands_supported(meta: &SessionMeta) -> bool {
    meta.provider == "antigravity" && RunMode::of(meta) == RunMode::Remote
}

/// Claude sessions are never offered Swarm, whatever a selector or an override
/// says, so their help, status and help revision do not depend on it.
fn swarm_supported(meta: &SessionMeta) -> bool {
    meta.provider != "claude-code"
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PostEditMode {
    Off,
    Shadow,
    Inject,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Capability {
    Commands,
    Subagents,
    Swarm,
    Workflows,
    CodeReads,
    CodeExtras,
    CodeChecks,
}

impl Capability {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Commands => "commands",
            Self::Subagents => "subagents",
            Self::Swarm => "swarm",
            Self::Workflows => "workflows",
            Self::CodeReads => "code_reads",
            Self::CodeExtras => "code_extras",
            Self::CodeChecks => "code_checks",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct CapabilityPolicy {
    pub run_mode: RunMode,
    pub commands: bool,
    pub subagents: bool,
    pub swarm: bool,
    pub workflows: bool,
    pub code_reads: bool,
    pub code_extras: bool,
    pub post_edit: PostEditMode,
}

impl CapabilityPolicy {
    fn defaults(config: &Config, meta: &SessionMeta) -> Self {
        let run_mode = RunMode::of(meta);
        let enabled = |key: &Key<Patterns>| {
            config
                .get(key)
                .iter()
                .any(|pattern| selector_matches(pattern, &meta.provider, run_mode))
        };
        let post_edit = if enabled(&schema::CAPABILITIES_POST_EDIT_INJECT) {
            PostEditMode::Inject
        } else if enabled(&schema::CAPABILITIES_POST_EDIT_OBSERVE) {
            PostEditMode::Shadow
        } else {
            PostEditMode::Off
        };
        Self {
            run_mode,
            commands: commands_supported(meta) && enabled(&schema::CAPABILITIES_COMMANDS),
            subagents: enabled(&schema::CAPABILITIES_SUBAGENTS),
            swarm: swarm_supported(meta) && enabled(&schema::CAPABILITIES_SWARM),
            workflows: enabled(&schema::CAPABILITIES_WORKFLOWS),
            code_reads: enabled(&schema::CAPABILITIES_CODE_READS),
            code_extras: enabled(&schema::CAPABILITIES_CODE_EXTRAS),
            post_edit,
        }
    }

    fn effective(mut self, update: Option<&Override>, meta: &SessionMeta, fenced: bool) -> Self {
        if let Some(update) = update {
            self.commands = update.commands.unwrap_or(self.commands);
            self.subagents = update.subagents.unwrap_or(self.subagents);
            self.swarm = update.swarm.unwrap_or(self.swarm);
            self.workflows = update.workflows.unwrap_or(self.workflows);
            self.code_reads = update.code_reads.unwrap_or(self.code_reads);
            self.code_extras = update.code_extras.unwrap_or(self.code_extras);
            self.post_edit = update.post_edit.unwrap_or(self.post_edit);
        }
        self.commands &= commands_supported(meta);
        self.swarm &= swarm_supported(meta);
        if fenced {
            self.commands = false;
            self.subagents = false;
            self.swarm = false;
            self.workflows = false;
        }
        self
    }

    fn widens(self, next: Self) -> bool {
        (!self.commands && next.commands)
            || (!self.subagents && next.subagents)
            || (!self.swarm && next.swarm)
            || (!self.workflows && next.workflows)
            || (!self.code_reads && next.code_reads)
            || (!self.code_extras && next.code_extras)
            || self.post_edit < next.post_edit
    }
}

fn selector_matches(selector: &str, provider: &str, mode: RunMode) -> bool {
    selector.split_once(':').is_some_and(|(id, selected_mode)| {
        (id == "*" || id == provider) && (selected_mode == "*" || selected_mode == mode.as_str())
    })
}

fn fenced(hub: &Hub, meta: &SessionMeta) -> bool {
    meta.system
        || meta.closing
        || meta.trashed_at_ms.is_some()
        || meta.is_orchestrated_child()
        || hub.is_managed_child(&meta.id)
}

pub fn policy(state: &AppState, meta: &SessionMeta) -> CapabilityPolicy {
    let defaults = CapabilityPolicy::defaults(&state.service_config.current(), meta);
    let current = decode(state.hub.setting(&key(&meta.id)));
    defaults.effective(current.as_ref(), meta, fenced(&state.hub, meta))
}

pub fn refusal(capability: Capability, meta: &SessionMeta) -> (&'static str, &'static str) {
    let provider = meta.provider.as_str();
    let run_mode = RunMode::of(meta);
    let native_antigravity = provider == "antigravity" && run_mode == RunMode::Native;
    let (code, message) = match capability {
        Capability::Commands if provider.starts_with("codex") => (
            "native_background_preferred",
            "Use your native exec_command tool (poll it with write_stdin) for background shell commands.",
        ),
        Capability::Commands if provider.starts_with("claude") => (
            "native_background_preferred",
            "Use the native Bash tool with run_in_background: true for background shell commands.",
        ),
        Capability::Commands if native_antigravity => (
            "native_background_preferred",
            "Use the native Antigravity run_command tool for background shell commands.",
        ),
        Capability::Subagents if provider.starts_with("codex") => (
            "native_subagents_preferred",
            "Use Codex's native subagent tools for subagents.",
        ),
        Capability::Subagents if provider.starts_with("claude") => (
            "native_subagents_preferred",
            "Use the native Agent tool for subagents.",
        ),
        Capability::Subagents if native_antigravity => (
            "native_subagents_preferred",
            "Use the native Antigravity invoke_subagent tool for subagents.",
        ),
        Capability::Commands => (
            "capability_disabled",
            "Matrix background commands are disabled for this session.",
        ),
        Capability::Subagents => (
            "capability_disabled",
            "Matrix subagents are disabled for this session.",
        ),
        Capability::Swarm => ("capability_disabled", "Swarm is disabled for this session."),
        Capability::Workflows => (
            "capability_disabled",
            "Workflows are disabled for this session.",
        ),
        Capability::CodeReads => (
            "capability_disabled",
            "Matrix code reads are disabled for this session.",
        ),
        Capability::CodeChecks => (
            "capability_disabled",
            "Matrix code checks are disabled for this session.",
        ),
        Capability::CodeExtras => (
            "native_search_preferred",
            "Use your native file search and read tools (rg, grep, Grep, Read) instead.",
        ),
    };
    crate::store::eval_facts::capture::observations::capability_refused(meta, capability.as_str());
    tracing::info!(
        event_name = signal_codes::SignalCode::CowboyCapabilityRefused.as_str(),
        capability = capability.as_str(),
        code,
        provider,
        run_mode = run_mode.as_str(),
    );
    (code, message)
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Override {
    schema: u16,
    revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    commands: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    subagents: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    swarm: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    workflows: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code_reads: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code_extras: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    post_edit: Option<PostEditMode>,
}

fn key(session: &str) -> String {
    format!("{SESSION_CAPABILITIES_PREFIX}{session}")
}

fn decode(raw: Option<Value>) -> Option<Override> {
    let document: Override = serde_json::from_value(raw?).ok()?;
    (document.schema == SCHEMA).then_some(document)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    revision: u64,
    values: Map<String, Value>,
}

impl Update {
    fn enables_unsupported(&self, meta: &SessionMeta) -> bool {
        let enables = |name| self.values.get(name) == Some(&Value::Bool(true));
        (enables("commands") && !commands_supported(meta))
            || (enables("swarm") && !swarm_supported(meta))
    }

    fn apply(self, current: Option<&Override>) -> Result<Override, &'static str> {
        if self.values.contains_key("schema") || self.values.contains_key("revision") {
            return Err("invalid_argument");
        }
        let mut raw = current.map_or_else(
            || json!({"schema": SCHEMA, "revision": 0}),
            |document| json!(document),
        );
        raw.as_object_mut()
            .expect("capability override is an object")
            .extend(self.values);
        serde_json::from_value(raw).map_err(|_| "invalid_argument")
    }
}

fn revision(current: Option<&Override>) -> u64 {
    current.map_or(0, |document| document.revision)
}

pub(super) fn inherit(hub: &Hub, source: &str, target: &str) {
    if let Some(mut document) = decode(hub.setting(&key(source))) {
        document.revision = 0;
        write_inherited(hub, target, document);
    }
}

/// Delegation snapshots the planner's effective capability flags across
/// Provider and run-mode defaults, while keeping any explicit override.
pub(super) fn inherit_effective(state: &AppState, source: &SessionMeta, target: &SessionMeta) {
    let config = state.service_config.current();
    let explicit = decode(state.hub.setting(&key(&source.id)));
    let effective = CapabilityPolicy::defaults(&config, source).effective(
        explicit.as_ref(),
        source,
        fenced(&state.hub, source),
    );
    let defaults = CapabilityPolicy::defaults(&config, target);
    let mut document = explicit.unwrap_or_default();
    document.schema = SCHEMA;
    document.revision = 0;
    // Use the effective value even for an explicit field, so a fenced
    // source cannot pass on a capability it does not actually hold.
    document.commands = inherited_flag(
        document.commands,
        effective.commands && commands_supported(target),
        defaults.commands,
    );
    document.subagents =
        inherited_flag(document.subagents, effective.subagents, defaults.subagents);
    document.swarm = inherited_flag(
        document.swarm,
        effective.swarm && swarm_supported(target),
        defaults.swarm,
    );
    document.workflows =
        inherited_flag(document.workflows, effective.workflows, defaults.workflows);
    document.code_reads = inherited_flag(
        document.code_reads,
        effective.code_reads,
        defaults.code_reads,
    );
    document.code_extras = inherited_flag(
        document.code_extras,
        effective.code_extras,
        defaults.code_extras,
    );
    document.post_edit =
        inherited_flag(document.post_edit, effective.post_edit, defaults.post_edit);
    write_inherited(&state.hub, &target.id, document);
}

fn inherited_flag<T: PartialEq>(explicit: Option<T>, effective: T, default: T) -> Option<T> {
    (explicit.is_some() || effective != default).then_some(effective)
}

fn write_inherited(hub: &Hub, target: &str, document: Override) {
    let _projection = PROJECTION.lock();
    let key = key(target);
    let value = json!(document);
    let snapshot = hub.with_settings_mut(|settings| {
        if settings.contains_key(&key) {
            return None;
        }
        Some(Hub::commit_setting_locked(
            settings,
            key.clone(),
            value.clone(),
        ))
    });
    if let Some(snapshot) = snapshot {
        hub.publish_setting(key, value, snapshot);
    }
}

fn view(
    defaults: CapabilityPolicy,
    current: Option<&Override>,
    meta: &SessionMeta,
    fenced: bool,
) -> Value {
    json!({
        "run_mode": defaults.run_mode,
        "defaults": defaults,
        "override": current,
        "effective": defaults.effective(current, meta, fenced),
        "revision": revision(current),
    })
}

/// The Agent API checks the target, regardless of its relationship to the caller.
pub fn ensure_narrowing(
    state: &AppState,
    meta: &SessionMeta,
    update: Update,
) -> Result<(), &'static str> {
    let current = decode(state.hub.setting(&key(&meta.id)));
    let revision_matches = revision(current.as_ref()) == update.revision;
    let unsupported = update.enables_unsupported(meta);
    let proposed = update.apply(current.as_ref())?;
    let defaults = CapabilityPolicy::defaults(&state.service_config.current(), meta);
    if revision_matches
        && (unsupported
            || widens(
                defaults,
                current.as_ref(),
                &proposed,
                meta,
                fenced(&state.hub, meta),
            ))
    {
        return Err(WIDENING_DENIED);
    }
    Ok(())
}

fn widens(
    defaults: CapabilityPolicy,
    current: Option<&Override>,
    proposed: &Override,
    meta: &SessionMeta,
    fenced: bool,
) -> bool {
    defaults
        .effective(current, meta, fenced)
        .widens(defaults.effective(Some(proposed), meta, fenced))
}

pub async fn session(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(session): Path<String>,
) -> Response {
    if !session_is_visible(&state.hub, &auth.principal, &session) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(info) = state.hub.session_info(&session) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let defaults = CapabilityPolicy::defaults(&state.service_config.current(), &info.meta);
    let current = decode(state.hub.setting(&key(&session)));
    Json(view(
        defaults,
        current.as_ref(),
        &info.meta,
        fenced(&state.hub, &info.meta),
    ))
    .into_response()
}

pub async fn configure_session(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(session): Path<String>,
    Json(update): Json<Update>,
) -> Response {
    // Finish the durable write and Hub projection even if the client disconnects.
    tokio::spawn(async move {
        let _write = WRITES.lock().await;
        save(&state, &auth, &session, update).await
    })
    .await
    .unwrap_or_else(|_| StatusCode::SERVICE_UNAVAILABLE.into_response())
}

fn conflict(current: Option<&Override>) -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({"error":{"code":"revision_conflict"},"current":current})),
    )
        .into_response()
}

async fn save(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    session: &str,
    update: Update,
) -> Response {
    if !authority_current(state, auth) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !session_is_visible(&state.hub, &auth.principal, session) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(info) = state.hub.session_info(session) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !auth
        .principal
        .can_mutate(info.meta.owner_user_id.as_deref())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(store) = &state.store else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let key = key(session);
    let expected = {
        let _projection = PROJECTION.lock();
        state.hub.setting(&key)
    };
    let current = decode(expected.clone());
    if revision(current.as_ref()) != update.revision {
        return conflict(current.as_ref());
    }
    let Some(next_revision) = update.revision.checked_add(1) else {
        return conflict(current.as_ref());
    };
    let unsupported = state
        .hub
        .session_info(session)
        .is_some_and(|info| update.enables_unsupported(&info.meta));
    let mut proposed = match update.apply(current.as_ref()) {
        Ok(proposed) => proposed,
        Err(code) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":{"code":code}})),
            )
                .into_response();
        }
    };
    // A continuation can expose its inherited revision before the queued
    // PutSetting has reached storage. Drain it before replacing that row.
    if current
        .as_ref()
        .is_some_and(|document| document.revision == 0)
        && let Some(receipt) = state.hub.store_barrier_for(&[session])
        && !matches!(
            tokio::time::timeout(std::time::Duration::from_secs(10), receipt).await,
            Ok(Ok(Ok(true)))
        )
    {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !authority_current(state, auth) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(info) = state.hub.session_info(session) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let defaults = CapabilityPolicy::defaults(&state.service_config.current(), &info.meta);
    let fenced = fenced(&state.hub, &info.meta);
    let agent = matches!(auth.caller, RequestCaller::Agent { .. });
    // Preserve existing documents for rollback, but refuse new enables
    // outside the supported cohort (even latent ones on an Agent write).
    if unsupported {
        let code = if agent {
            WIDENING_DENIED
        } else {
            "capability_disabled"
        };
        return (StatusCode::FORBIDDEN, Json(json!({"error":{"code":code}}))).into_response();
    }
    // Recheck under the same lock as the CAS so another control request or a
    // Service reload between Agent API admission and dispatch cannot widen.
    if agent && widens(defaults, current.as_ref(), &proposed, &info.meta, fenced) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":{"code":WIDENING_DENIED}})),
        )
            .into_response();
    }
    proposed.revision = next_revision;
    let value = json!(proposed);
    match store
        .compare_and_put_setting(&key, expected.as_ref(), &value)
        .await
    {
        Ok(true) => {
            let _projection = PROJECTION.lock();
            let actual = state.hub.setting(&key);
            if actual != expected {
                // An inherited revision was published while a first edit
                // was in flight. Its queued write wins; observe and retry.
                return conflict(decode(actual).as_ref());
            }
            state.hub.load_settings(vec![(key, value)]);
            Json(view(defaults, Some(&proposed), &info.meta, fenced)).into_response()
        }
        Ok(false) => {
            let Ok(durable) = store.get_setting(&key).await else {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            };
            let _projection = PROJECTION.lock();
            let actual = state.hub.setting(&key);
            if actual != expected {
                return conflict(decode(actual).as_ref());
            }
            if let Some(durable) = durable {
                state.hub.load_settings(vec![(key, durable.clone())]);
                conflict(decode(Some(durable)).as_ref())
            } else {
                conflict(current.as_ref())
            }
        }
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

fn authority_current(state: &AppState, auth: &AuthenticatedProductRequest) -> bool {
    !state.product_auth_enabled
        || auth
            .permissions
            .as_ref()
            .is_some_and(|permissions| permissions.current(&state.hub, &auth.principal.username))
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn capability_exposure_code_checks_refusal() {
    let hub = Hub::new();
    let meta = test_support::register(&hub, "code-checks", "codex", false);
    assert_eq!(
        refusal(Capability::CodeChecks, &meta),
        (
            "capability_disabled",
            "Matrix code checks are disabled for this session."
        )
    );
}

#[cfg(test)]
#[test]
fn capability_exposure_treats_colocated_binding_as_native() {
    let hub = Hub::new();
    let mut meta = test_support::register(&hub, "colocated-ag", "antigravity", true);
    assert_eq!(RunMode::of(&meta), RunMode::Remote);
    let pending = crate::execution_environment::ColocatedPendingV1 {
        schema: 1,
        phase: crate::execution_environment::COLOCATED_PENDING_PHASE.into(),
        preparation_id: "prep-1".into(),
        session_id: "colocated-ag".into(),
        machine_id: "hawk".into(),
        workspace_id: "columbus".into(),
        source_path: "/source/columbus".into(),
        account_id: "5f5f8e08-c104-4982-be58-717f0be79f01".parse().unwrap(),
        base_session_id: None,
        include_uncommitted: None,
    };
    let finalized = pending
        .finalize(
            crate::execution_environment::WorkspaceLocation {
                id: "columbus".into(),
                worktree_id: "colocated-ag".into(),
                source_path: "/source/columbus".into(),
                cwd: "/worktrees/colocated-ag".into(),
            },
            "incarnation-1".into(),
        )
        .unwrap();
    meta.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
        serde_json::to_value(&finalized).unwrap(),
    ));
    assert_eq!(RunMode::of(&meta), RunMode::Native);
    assert!(!commands_supported(&meta));
    let cfg = Config::defaults(crate::config::Scope::Service);
    let defaults = CapabilityPolicy::defaults(&cfg, &meta);
    let legacy = decode(Some(json!({"schema":1,"revision":1,"commands":true}))).unwrap();
    assert!(!defaults.effective(Some(&legacy), &meta, false).commands);
}
