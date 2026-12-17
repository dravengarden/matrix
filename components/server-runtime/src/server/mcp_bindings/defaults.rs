//! Directory MCP defaults. Creation pins the Plugin generation active on the
//! session's execution Machine; the policy is committed and prepared once the
//! execution binding is final and before the first worker launch. A failure
//! never blocks an ordinary directory session: it runs without the binding
//! and keeps the reason. A delegated session with inherited bindings waits
//! for the selected policy instead of silently losing it.
use super::*;
use crate::core::settings_keys::SESSION_MCP_DEFAULT_PREFIX;
use crate::machine_protocol::{PluginInstallationState, PluginInventory};
use crate::session_folders::defaults::{DefaultKey, McpBindingDefault, mcp_bindings};

const PREPARE_ATTEMPTS: usize = 5;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Outcome {
    Pending {
        bindings: Vec<Binding>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        required: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Applied {
        epoch: String,
        bindings: Vec<Binding>,
    },
    Skipped {
        reason: String,
    },
}

fn key(session: &str) -> String {
    format!("{SESSION_MCP_DEFAULT_PREFIX}{session}")
}

fn load(hub: &Hub, session: &str) -> Option<Outcome> {
    serde_json::from_value(hub.setting(&key(session))?).ok()
}

fn record(hub: &Hub, session: &str, outcome: &Outcome) {
    if let Outcome::Skipped { reason } = outcome {
        tracing::warn!(session = %session, %reason, "directory MCP default not applied");
    }
    hub.set_setting(key(session), json!(outcome));
}

/// The recorded outcome, projected next to the session's MCP policy.
pub fn observation(hub: &Hub, session: &str) -> serde_json::Value {
    hub.setting(&key(session))
        .unwrap_or(serde_json::Value::Null)
}

/// Resolve the creating directory's default for a just-registered session.
pub async fn resolve_at_creation(
    state: &AppState,
    principal: &crate::product_auth::ProductPrincipal,
    session: &str,
    folder: Option<&str>,
) {
    if let Some(db) = &state.store {
        match db.frozen_policy(session).await {
            Ok(Some(snapshot)) => {
                let required = snapshot.required_mcp();
                if let Some(bindings) = snapshot
                    .maximum
                    .mcp
                    .as_ref()
                    .filter(|b| !b.is_empty())
                    .cloned()
                {
                    record(
                        &state.hub,
                        session,
                        &Outcome::Pending {
                            bindings,
                            required,
                            reason: None,
                        },
                    );
                } else if !matches!(load(&state.hub, session), Some(Outcome::Skipped { .. })) {
                    record(
                        &state.hub,
                        session,
                        &Outcome::Applied {
                            epoch: snapshot.signed_epoch().unwrap_or_default().to_owned(),
                            bindings: Vec::new(),
                        },
                    );
                }
                return;
            }
            Err(_) => return,
            Ok(None) => {}
        }
    }
    let Ok(defaults) = super::super::folder_defaults::resolve(state, principal, folder) else {
        return;
    };
    let Some(Some(value)) = defaults.values.get(&DefaultKey::McpBindings) else {
        return;
    };
    let outcome = match pin(state, session, value).await {
        Ok(bindings) => Outcome::Pending {
            bindings,
            required: false,
            reason: None,
        },
        Err(reason) => Outcome::Skipped { reason },
    };
    record(&state.hub, session, &outcome);
}

/// An explicit current policy takes precedence over the recorded directory
/// outcome. In particular, an empty policy must not resurrect an old binding.
pub(in crate::server) fn bindings_from_session(
    hub: &Hub,
    source: &SessionMeta,
) -> Result<Vec<Binding>, &'static str> {
    if let Some(raw) = hub.setting(&super::key(&source.id)) {
        if raw.is_null() {
            return Ok(Vec::new());
        }
        let policy = Stored::decode(raw).ok_or("invalid_stored_policy")?;
        if !policy.bindings.is_empty()
            && (Placement::from_meta(source).ok().as_ref() != Some(&policy.placement)
                || hub.is_managed_child(&source.id))
        {
            return Err("placement_changed");
        }
        return Ok(policy.bindings);
    }
    if let Some(Outcome::Pending { bindings, .. }) = load(hub, &source.id) {
        crate::mcp_binding::validate_bindings(&bindings).map_err(|_| "invalid_bindings")?;
        return Ok(bindings);
    }
    // Applied outcomes describe a Stored policy; they are not independent
    // grants. A skipped or removed policy has nothing to inherit.
    Ok(Vec::new())
}

/// Native MCP bindings need an authoritative execution binding.
pub fn requires_bound_execution(hub: &Hub, source: &SessionMeta) -> Result<bool, &'static str> {
    Ok(!bindings_from_session(hub, source)?.is_empty())
}

/// Recreate the planner's bindings in the executor's own execution scope.
/// Keep any binding selected by the target's folder, and never copy the
/// source's policy epoch, placement, or per-session app view grants.
pub(in crate::server) fn inherit_from_session(
    hub: &Hub,
    source: &SessionMeta,
    target: &SessionMeta,
) -> Result<(), String> {
    // A directory decision owns its required flag, including an optional
    // pending installation or a skipped selection. Never promote it here.
    if hub.setting(&super::key(&target.id)).is_some() || load(hub, &target.id).is_some() {
        return Ok(());
    }
    let bindings = bindings_from_session(hub, source)?;
    if bindings.is_empty() {
        return Ok(());
    }
    let placement = execution_machine(hub, &target.id);
    record(
        hub,
        &target.id,
        &Outcome::Pending {
            bindings,
            required: true,
            reason: placement.as_ref().err().cloned(),
        },
    );
    placement.map(drop)
}

/// The Controller's ordinary launch hook must hold direct opens and reloads
/// while an inherited MCP policy is being prepared. Single-Machine directory
/// defaults are applied at dispatch, rather than by a keeper preparation:
/// hold a direct launch until that attempt has produced an outcome as well.
pub fn launch_mcp(
    hub: &Hub,
    session: &SessionMeta,
) -> anyhow::Result<Option<Box<crate::mcp_binding::NativeLaunchPlan>>> {
    if let Some(Outcome::Pending {
        required, reason, ..
    }) = load(hub, &session.id)
        && (required
            || session
                .execution_binding
                .as_ref()
                .is_none_or(|binding| binding.is_colocated()))
    {
        anyhow::bail!(
            "{} MCP bindings are not ready: {}",
            if required { "Inherited" } else { "Directory" },
            reason.as_deref().unwrap_or("preparing the session policy")
        );
    }
    let plan = super::launch_mcp(hub, session)?;
    if crate::store::eval_facts::capture::enabled() && !session.system {
        use crate::store::eval_facts::capture::observations::{
            SessionContext, prompt_footprint_for,
        };
        let overrides = hub.session_experiment_overrides(&session.id);
        let context = SessionContext::from_meta(session).with_mcp_config(overrides.as_ref(), None);
        let (tools, instructions) = cowboy::agent_mcp::resident_footprint();
        prompt_footprint_for(&session.id, || context.clone(), "matrix_mcp_tools", tools);
        prompt_footprint_for(
            &session.id,
            || context,
            "matrix_mcp_instructions",
            instructions,
        );
    }
    Ok(plan)
}

async fn pin(state: &AppState, session: &str, value: &str) -> Result<Vec<Binding>, String> {
    let machine = execution_machine(&state.hub, session)?;
    let meta = state.hub.session_info(session).ok_or("session removed")?;
    super::local_support(state, &meta.meta)?;
    pin_on(state, &machine, value).await
}

/// The bindings a new session's frozen policy starts from.
#[derive(Default)]
pub(in crate::server) struct Selection {
    pub bindings: Vec<Binding>,
    pub required: bool,
    /// Why a directory default selected nothing.
    pub skipped: Option<String>,
}

/// Keep why a reserved policy admits none of the directory's bindings. The
/// session is registered later; [`resolve_at_creation`] leaves this in place.
pub(in crate::server) fn skip(hub: &Hub, session: &str, reason: String) {
    record(hub, session, &Outcome::Skipped { reason });
}

/// `placement` says whether the session will run where bindings can mount.
pub(in crate::server) async fn selection(
    state: &AppState,
    machine: &str,
    principal: &crate::product_auth::ProductPrincipal,
    folder: Option<&str>,
    parent: Option<&str>,
    placement: Result<(), String>,
) -> Result<Selection, String> {
    let defaults = super::super::folder_defaults::resolve(state, principal, folder)?;
    let capable = placement.and_then(|()| {
        state
            .machine_control
            .connection_protocol(machine)
            .is_some_and(|(_, v)| {
                v >= crate::machine_protocol::MCP_NATIVE_CONFIRMATION_PROTOCOL_VERSION
            })
            .then_some(())
            .ok_or_else(|| {
                format!("execution Machine {machine} is offline or does not support MCP bindings")
            })
    });
    if let Some(value) = defaults.values.get(&DefaultKey::McpBindings) {
        let Some(raw) = value else {
            return Ok(Selection::default());
        };
        let pinned = match capable {
            Ok(()) => pin_on(state, machine, raw).await,
            Err(reason) => Err(reason),
        };
        return Ok(match pinned {
            Ok(bindings) => Selection {
                bindings,
                ..Selection::default()
            },
            Err(reason) => Selection {
                skipped: Some(reason),
                ..Selection::default()
            },
        });
    }
    if let Some(id) = parent {
        let source = state.hub.session_info(id).ok_or("parent_unavailable")?.meta;
        if source.owner_user_id.as_deref() != Some(&principal.user_id) {
            return Err("parent_unavailable".into());
        }
        let selected = bindings_from_session(&state.hub, &source)?;
        if !selected.is_empty() && capable.is_err() {
            return Err("unsupported_mcp_placement".into());
        }
        return Ok(Selection {
            bindings: selected,
            required: true,
            skipped: None,
        });
    }
    Ok(Selection::default())
}

async fn pin_on(state: &AppState, machine: &str, value: &str) -> Result<Vec<Binding>, String> {
    let defaults = mcp_bindings(value)?;
    let store = state.store.as_ref().ok_or("Machine registry unavailable")?;
    let record = store
        .list_machines()
        .await
        .map_err(|_| "Machine registry unavailable")?
        .into_iter()
        .find(|record| record.id == machine && !record.revoked)
        .ok_or_else(|| format!("execution Machine {machine} is not enrolled"))?;
    let bindings = resolve(
        &defaults,
        &super::super::execution::sessions::providers(&record),
        machine,
        |plugin, digest| {
            state
                .plugin_catalog
                .resolve_mcp_server(plugin, digest)
                .ok()
                .map(|contract| {
                    // An app-only tool belongs to its view, never to a session.
                    let mut tools = contract.tools.clone();
                    tools.retain(|tool| contract.model_visible(tool));
                    (tools, contract.sources)
                })
        },
    )?;
    crate::mcp_binding::validate_bindings(&bindings)
        .map_err(|error| format!("invalid MCP bindings: {error}"))?;
    Ok(bindings)
}

/// Pin the generation on the project Machine, even while the worktree is
/// being prepared. A pending intent is not yet sufficient to admit a policy.
fn execution_machine(hub: &Hub, session: &str) -> Result<String, String> {
    let meta = hub.session_info(session).ok_or("session removed")?.meta;
    if meta.system || hub.is_managed_child(session) {
        return Err("managed and system sessions cannot use MCP bindings".into());
    }
    if meta.is_orchestrated_child() {
        let allow_mcp = meta
            .subagent_policy
            .as_ref()
            .is_some_and(|policy| policy.enable_mcp_tools)
            || meta
                .swarm_policy
                .as_ref()
                .is_some_and(|policy| policy.enable_mcp_tools);
        if !allow_mcp {
            return Err("non-MCP orchestrated child sessions cannot use MCP bindings".into());
        }
    }
    if let Some(binding) = &meta.execution_binding
        && binding.is_colocated()
    {
        if let Some(pending) = binding.colocated_pending() {
            if meta.provider == "antigravity"
                && pending.session_id == meta.id
                && pending.machine_id == meta.machine_id
                && pending.account_id == meta.provider_account_id
                && pending.source_path == meta.cwd
            {
                return Ok(pending.machine_id);
            }
            return Err("invalid_execution_binding".into());
        }
        return Placement::from_meta(&meta)
            .map(|placement| placement.execution_machine)
            .map_err(str::to_owned);
    }
    match &meta.execution_binding {
        // A session without an execution binding runs where its project is.
        None if meta.workspace_id.is_some() => Ok(meta.machine_id),
        None => Err("MCP bindings need a session created in an enrolled Machine workspace".into()),
        Some(binding) => binding
            .preparation()
            .map(|preparation| preparation.machine_id)
            .ok_or_else(|| "MCP bindings need an execution binding still in preparation".into()),
    }
}

/// Each default selects the generation currently active on the Machine, with
/// no more than that generation's signed contract offers. The Machine checks
/// the contract again, so one this Catalog cannot resolve is not narrowed.
fn resolve(
    defaults: &[McpBindingDefault],
    installed: &[PluginInventory],
    machine: &str,
    contract: impl Fn(&str, &str) -> Option<(Vec<String>, Vec<String>)>,
) -> Result<Vec<Binding>, String> {
    defaults
        .iter()
        .map(|default| {
            let id = &default.plugin_id;
            let mut active = installed.iter().filter(|plugin| {
                plugin.plugin_id == *id
                    && plugin.plugin_kind == cowboy_plugin_sdk::PluginKind::McpServer
                    && plugin.state == PluginInstallationState::Active
            });
            let plugin = active
                .next()
                .ok_or_else(|| format!("MCP Plugin {id} is not installed on Machine {machine}"))?;
            if active.any(|other| other.generation_digest != plugin.generation_digest) {
                return Err(format!(
                    "MCP Plugin {id} has several active generations on Machine {machine}"
                ));
            }
            let mut selected = default.clone();
            if let Some((tools, sources)) = contract(id, &plugin.generation_digest)
                && !selected.retain(&tools, &sources)
            {
                return Err(format!(
                    "MCP Plugin {id} on Machine {machine} offers none of the selected tools"
                ));
            }
            Ok(selected.binding(plugin.generation_digest.clone()))
        })
        .collect()
}

/// Keep an applied outcome on the policy that a generation advance replaced.
pub(super) fn follow(hub: &Hub, session: &str, previous: &str, next: &Stored) {
    if matches!(load(hub, session), Some(Outcome::Applied { epoch, .. }) if epoch == previous) {
        record(
            hub,
            session,
            &Outcome::Applied {
                epoch: next.epoch.clone(),
                bindings: next.bindings.clone(),
            },
        );
    }
}

/// Commit a pending default before the session's first launch. Idempotent and
/// serialized; a session still preparing its execution binding stays pending.
pub async fn apply(state: &AppState, session: &str) {
    if !matches!(load(&state.hub, session), Some(Outcome::Pending { .. })) {
        return;
    }
    let _serial = state.extensions.bindings.defaults.lock().await;
    let Some(Outcome::Pending {
        bindings, required, ..
    }) = load(&state.hub, session)
    else {
        return;
    };
    let Some(meta) = state.hub.session_info(session).map(|info| info.meta) else {
        return;
    };
    let preparing = match &meta.execution_binding {
        Some(binding) => binding.preparation().is_some() || binding.colocated_pending().is_some(),
        None => meta.awaits_workspace_preparation(),
    };
    if preparing {
        return;
    }
    let outcome = match commit(state, &meta, bindings.clone(), required).await {
        Ok(stored) => Outcome::Applied {
            epoch: stored.epoch,
            bindings: stored.bindings,
        },
        Err(reason) if required => {
            tracing::warn!(session, %reason, "inherited MCP policy remains pending");
            Outcome::Pending {
                bindings,
                required,
                reason: Some(reason),
            }
        }
        Err(reason) => Outcome::Skipped { reason },
    };
    record(&state.hub, session, &outcome);
}

async fn commit(
    state: &AppState,
    meta: &SessionMeta,
    bindings: Vec<Binding>,
    required: bool,
) -> Result<Stored, String> {
    let current = if required {
        Stored::load(&state.hub, &meta.id)
    } else {
        None
    };
    // A surviving worker can only resume an already committed required
    // policy, never receive a new policy during its lifetime.
    if state.supervisor.has_live_worker(&meta.id) && current.is_none() {
        return Err("the agent started before the directory MCP default was applied".into());
    }
    let store = state.store.as_ref().ok_or("storage unavailable")?;
    let policies = &state.extensions.bindings;
    let stored = if let Some(current) = current {
        // The previous preparation may have committed its policy before
        // failing to obtain a launch plan. Reuse that policy (or an explicit
        // owner edit) rather than replacing it under a new epoch.
        if Placement::from_meta(meta).ok().as_ref() != Some(&current.placement) {
            return Err("MCP policy placement changed".into());
        }
        current
    } else {
        policies
            .replace(
                &state.hub,
                store,
                meta,
                // View grants are per session and never inherited.
                Update {
                    expected_epoch: None,
                    bindings,
                    apps: std::collections::BTreeMap::new(),
                },
            )
            .await
            .map_err(|code| format!("MCP policy refused: {code}"))?
    };
    if stored.bindings.is_empty() {
        return Ok(stored);
    }
    let mut last = String::new();
    for attempt in 0..PREPARE_ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        match state
            .extensions
            .launches
            .prepare(state, &meta.id, &stored.epoch)
            .await
        {
            Ok(()) => return Ok(stored),
            Err(error) => last = format!("{error:#}"),
        }
    }
    if required {
        return Err(format!("MCP launch preparation failed: {last}"));
    }
    // A policy that cannot be prepared would refuse every launch.
    let cleared = policies
        .replace(
            &state.hub,
            store,
            meta,
            Update {
                expected_epoch: Some(stored.epoch),
                bindings: Vec::new(),
                apps: std::collections::BTreeMap::new(),
            },
        )
        .await;
    Err(match cleared {
        Ok(_) => format!("MCP launch preparation failed: {last}"),
        Err(code) => {
            format!("MCP launch preparation failed: {last}; clearing the policy failed: {code}")
        }
    })
}

pub(in crate::server) async fn verify_required(
    state: &AppState,
    session: &str,
) -> Result<(), String> {
    let Some(db) = &state.store else {
        return Ok(());
    };
    let Some(snapshot) = db.frozen_policy(session).await.map_err(|cause| {
        tracing::warn!(depth = cause.chain().count(), "invalid session policy");
        "invalid_session_policy"
    })?
    else {
        return Ok(());
    };
    if !snapshot.required_mcp() {
        return Ok(());
    }
    let Some(bindings) = snapshot.maximum.mcp.as_ref().filter(|bs| !bs.is_empty()) else {
        return Ok(());
    };
    let live = Stored::load(&state.hub, session).ok_or("required_mcp_missing")?;
    if !bindings.iter().all(|b| {
        live.bindings
            .iter()
            .any(|active| active.name == b.name && snapshot.maximum.admits_binding(active, None))
    }) {
        return Err("required_mcp_revoked".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution_environment::ExecutionBinding;

    fn installed(plugin_id: &str, kind: &str, state: &str) -> PluginInventory {
        serde_json::from_value(json!({
            "plugin_id": plugin_id, "plugin_version": "0.3.0", "plugin_kind": kind,
            "generation_digest": format!("sha256:{}", "b".repeat(64)),
            "contract_fingerprint": format!("sha256:{}", "c".repeat(64)), "state": state,
        }))
        .unwrap()
    }

    fn suger() -> Vec<McpBindingDefault> {
        mcp_bindings(r#"[{"name":"suger","plugin_id":"suger","tools":["suger_status","suger_read"],"sources":["github","local_env"]}]"#).unwrap()
    }

    #[test]
    fn resolution_pins_the_active_generation_of_the_named_mcp_plugin() {
        let bindings = resolve(
            &suger(),
            &[
                installed("other", "mcp_server", "active"),
                installed("suger", "mcp_server", "active"),
            ],
            "hawk",
            |_, _| None,
        )
        .unwrap();
        assert_eq!(
            json!(bindings),
            json!([{"name":"suger","server":{"plugin_id":"suger","generation_digest":format!("sha256:{}", "b".repeat(64))},
                "tools":["suger_status","suger_read"],"sources":["github","local_env"]}])
        );
    }

    #[test]
    fn missing_inactive_or_wrong_kind_plugins_are_not_installed() {
        for inventory in [
            vec![],
            vec![installed("suger", "mcp_server", "installing")],
            vec![installed("suger", "agent_provider", "active")],
        ] {
            assert_eq!(
                resolve(&suger(), &inventory, "hawk", |_, _| None).unwrap_err(),
                "MCP Plugin suger is not installed on Machine hawk"
            );
        }
    }

    #[test]
    fn the_installed_generation_narrows_a_default_and_ambiguity_fails_closed() {
        let names = |values: &[&str]| values.iter().map(ToString::to_string).collect::<Vec<_>>();
        let active = installed("suger", "mcp_server", "active");
        let one = std::slice::from_ref(&active);
        // The generation offers more than the owner selected, and less.
        let contract = |_: &str, digest: &str| {
            assert_eq!(digest, active.generation_digest);
            Some((
                names(&["suger_read", "suger_write"]),
                names(&["github", "mail"]),
            ))
        };
        let bindings = resolve(&suger(), one, "hawk", contract).unwrap();
        assert_eq!(bindings[0].tools, ["suger_read"]);
        assert_eq!(bindings[0].sources, ["github"]);
        assert!(
            resolve(&suger(), one, "hawk", |_, _| {
                Some((names(&["suger_write"]), Vec::new()))
            })
            .unwrap_err()
            .contains("none of the selected tools")
        );
        let mut other = active.clone();
        other.generation_digest = format!("sha256:{}", "d".repeat(64));
        assert!(
            resolve(&suger(), &[active.clone(), other], "hawk", |_, _| None)
                .unwrap_err()
                .contains("several active generations")
        );
    }

    #[test]
    fn single_machine_sessions_qualify_in_their_own_workspace() {
        let hub = Hub::new();
        let mut meta = super::super::super::capability_exposure::test_support::register(
            &hub, "local", "codex", false,
        );
        assert!(meta.execution_binding.is_none());
        meta.workspace_id = Some("matrix".into());
        meta.machine_id = "hawk".into();
        let hub = Hub::new();
        assert!(hub.project_persisted_session(meta.clone()));
        assert_eq!(execution_machine(&hub, &meta.id).unwrap(), "hawk");
        // A direct open waits for the policy; a skipped default does not.
        record(
            &hub,
            &meta.id,
            &Outcome::Pending {
                bindings: vec![super::super::tests::binding()],
                required: false,
                reason: None,
            },
        );
        assert!(launch_mcp(&hub, &meta).is_err());
        record(
            &hub,
            &meta.id,
            &Outcome::Skipped {
                reason: "unsupported".into(),
            },
        );
        assert!(launch_mcp(&hub, &meta).unwrap().is_none());
    }

    #[test]
    fn system_and_unregistered_workspace_sessions_are_skipped_with_a_reason() {
        let hub = Hub::new();
        for (id, system) in [("plain", false), ("system", true)] {
            hub.create_local_session(
                id.into(),
                "codex".into(),
                "/tmp".into(),
                "t".into(),
                crate::core::SessionOrigin::Web,
                system,
            );
        }
        assert!(
            execution_machine(&hub, "plain")
                .unwrap_err()
                .contains("enrolled Machine workspace")
        );
        assert!(
            execution_machine(&hub, "system")
                .unwrap_err()
                .contains("system sessions")
        );
        assert!(execution_machine(&hub, "missing").is_err());
    }

    #[tokio::test]
    async fn colocated_defaults_pin_the_pending_and_finalized_project_machine() {
        let (_, mut meta, _, _, _root) = super::super::tests::fixture().await;
        let colocated = super::super::tests::set_colocated(&mut meta);
        meta.cwd = colocated.pending.source_path.clone();
        meta.execution_binding = Some(ExecutionBinding::from_record(json!(colocated.pending)));
        let hub = Hub::new();
        assert!(hub.project_persisted_session(meta.clone()));
        assert_eq!(execution_machine(&hub, &meta.id).unwrap(), "hawk");
        assert_eq!(
            Placement::from_meta(&meta).unwrap_err(),
            "invalid_execution_binding"
        );

        hub.publish_colocated_workspace(&colocated).unwrap();
        assert_eq!(execution_machine(&hub, &meta.id).unwrap(), "hawk");
        let finalized = hub.session_info(&meta.id).unwrap().meta;
        assert_eq!(
            Placement::from_meta(&finalized).unwrap().execution_machine,
            "hawk"
        );
        record(
            &hub,
            &meta.id,
            &Outcome::Pending {
                bindings: vec![super::super::tests::binding()],
                required: false,
                reason: None,
            },
        );
        assert!(launch_mcp(&hub, &finalized).is_err());
        record(
            &hub,
            &meta.id,
            &Outcome::Skipped {
                reason: "not installed".into(),
            },
        );
        assert!(launch_mcp(&hub, &finalized).unwrap().is_none());

        for base in [meta, finalized] {
            for fault in ["machine", "account", "cwd", "provider"] {
                let mut changed = base.clone();
                match fault {
                    "machine" => changed.machine_id = "falcon".into(),
                    "account" => changed.provider_account_id = Default::default(),
                    "cwd" => changed.cwd = "/other".into(),
                    "provider" => changed.provider = "codex".into(),
                    _ => unreachable!(),
                }
                let hub = Hub::new();
                assert!(hub.project_persisted_session(changed.clone()));
                assert!(execution_machine(&hub, &changed.id).is_err(), "{fault}");
            }
        }
    }

    #[test]
    fn outcomes_round_trip_as_tagged_settings() {
        let hub = Hub::new();
        record(
            &hub,
            "s",
            &Outcome::Skipped {
                reason: "not installed".into(),
            },
        );
        assert_eq!(
            observation(&hub, "s"),
            json!({"state":"skipped","reason":"not installed"})
        );
        assert!(matches!(load(&hub, "s"), Some(Outcome::Skipped { .. })));
        assert_eq!(observation(&hub, "none"), serde_json::Value::Null);
    }

    #[test]
    fn delegate_inherits_pending_bindings_unless_the_folder_already_selected_them() {
        let hub = Hub::new();
        let source = super::super::super::capability_exposure::test_support::register(
            &hub,
            "source",
            "claude-code",
            true,
        );
        let bindings = resolve(
            &suger(),
            &[installed("suger", "mcp_server", "active")],
            "hawk",
            |_, _| None,
        )
        .unwrap();
        let pending = Outcome::Pending {
            bindings: bindings.clone(),
            required: false,
            reason: None,
        };
        record(&hub, &source.id, &pending);
        let target = |id: &str| {
            let mut target = source.clone();
            target.id = id.into();
            target.provider = "codex".into();
            target.execution_binding = Some(ExecutionBinding::from_record(json!({
                "schema":1,"phase":"preparing",
                "runtime":{"machine_id":"ovh","cwd":format!("/runtime/{id}")},
                "machine_id":"hawk","workspace_id":"cowboy","source_path":"/sources/cowboy",
                "executor_digest":format!("sha256:{}", "ab".repeat(32))
            })));
            assert!(hub.project_persisted_session(target.clone()));
            target
        };
        let denied = target("denied");
        let empty = Outcome::Applied {
            epoch: "a".repeat(32),
            bindings: Vec::new(),
        };
        record(&hub, &denied.id, &empty);
        inherit_from_session(&hub, &source, &denied).unwrap();
        assert_eq!(load(&hub, &denied.id), Some(empty));
        let inherited = target("inherited");
        assert!(requires_bound_execution(&hub, &source).unwrap());
        inherit_from_session(&hub, &source, &inherited).unwrap();
        assert_eq!(
            load(&hub, &inherited.id),
            Some(Outcome::Pending {
                bindings: bindings.clone(),
                required: true,
                reason: None
            })
        );
        assert!(
            launch_mcp(&hub, &inherited)
                .unwrap_err()
                .to_string()
                .contains("Inherited MCP bindings are not ready")
        );
        let folder_target = target("folder");
        let mut folder_bindings = bindings;
        folder_bindings[0].tools.truncate(1);
        let folder = Outcome::Pending {
            bindings: folder_bindings.clone(),
            required: false,
            reason: None,
        };
        record(&hub, &folder_target.id, &folder);
        assert!(launch_mcp(&hub, &folder_target).unwrap().is_none());
        inherit_from_session(&hub, &source, &folder_target).unwrap();
        assert_eq!(
            load(&hub, &folder_target.id),
            Some(Outcome::Pending {
                bindings: folder_bindings,
                required: false,
                reason: None
            })
        );
    }

    #[test]
    fn delegate_does_not_resurrect_a_removed_mcp_policy_from_an_applied_outcome() {
        let hub = Hub::new();
        let source = super::super::super::capability_exposure::test_support::register(
            &hub,
            "source",
            "claude-code",
            true,
        );
        let bindings = resolve(
            &suger(),
            &[installed("suger", "mcp_server", "active")],
            "hawk",
            |_, _| None,
        )
        .unwrap();
        record(
            &hub,
            &source.id,
            &Outcome::Applied {
                epoch: "old".into(),
                bindings,
            },
        );
        assert!(!requires_bound_execution(&hub, &source).unwrap());
    }
}
