//! Durable Tier B subagent child identity & trusted launch policy on `Hub`.

use super::{Hub, HubInner};
use crate::model::settings_keys::{
    SESSION_SUBAGENT_PARENT_PREFIX, SESSION_SUBAGENT_POLICY_PREFIX, SESSION_SWARM_IDENTITY_PREFIX,
    SESSION_SWARM_POLICY_PREFIX, SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX,
    SESSION_WORKFLOW_AGENT_POLICY_PREFIX,
};
use crate::runtime_wire::{SubagentLaunchPolicy, SwarmLaunchPolicy, WorkflowAgentLaunchPolicy};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Weak};

/// Persisted immutable Stage 4 workflow child agent identity stored under
/// `session_workflow_agent_identity:<child_session_id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PersistedWorkflowAgentIdentity {
    workflow_id: String,
    parent_session_id: String,
    agent_id: String,
}

/// Persisted immutable Swarm worker identity stored under
/// `session_swarm_identity:<worker_session_id>` (workers ONLY; Coordinators
/// NEVER persist this setting or carry `SessionMeta.swarm_*` fields).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PersistedSwarmIdentity {
    swarm_id: String,
    coordinator_session_id: String,
    member_id: String,
    member_name: String,
}

/// RAII lease held across an in-flight Tier B `start_subagent` so cleanup,
/// kill, Clear, revocation, and reconciler sweeps cannot prematurely confirm
/// cleanup before the start driver finishes or aborts.
pub struct SubagentStartLease {
    hub: Weak<HubInner>,
    child_session_id: String,
}

impl Drop for SubagentStartLease {
    fn drop(&mut self) {
        if let Some(inner) = self.hub.upgrade() {
            let mut leases = inner.subagent_start_leases.lock();
            if let Some(count) = leases.get_mut(&self.child_session_id) {
                if *count <= 1 {
                    leases.remove(&self.child_session_id);
                } else {
                    *count -= 1;
                }
            }
        }
    }
}

impl Hub {
    #[must_use]
    pub fn acquire_subagent_start_lease(&self, child_session_id: &str) -> SubagentStartLease {
        let mut leases = self.inner.subagent_start_leases.lock();
        *leases.entry(child_session_id.to_owned()).or_insert(0) += 1;
        SubagentStartLease {
            hub: Arc::downgrade(&self.inner),
            child_session_id: child_session_id.to_owned(),
        }
    }

    #[must_use]
    pub fn has_subagent_start_in_flight(&self, child_session_id: &str) -> bool {
        self.inner
            .subagent_start_leases
            .lock()
            .get(child_session_id)
            .copied()
            .unwrap_or(0)
            > 0
    }

    #[must_use]
    pub fn is_subagent_child(&self, session_id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|s| s.meta.subagent_parent_id.is_some())
    }

    /// Notify viewers of `coordinator_session_id` that its Swarm state changed.
    pub fn broadcast_swarm_updated(&self, coordinator_session_id: &str, swarm_id: &str) {
        self.fanout(super::Outbound::SwarmUpdated {
            session_id: coordinator_session_id.to_owned(),
            swarm_id: swarm_id.to_owned(),
        });
    }

    /// Notify viewers of `parent_session_id` that a Stage 4 workflow changed.
    pub fn broadcast_workflow_updated(
        &self,
        parent_session_id: &str,
        workflow_id: &str,
        state: &str,
    ) {
        self.fanout(super::Outbound::WorkflowUpdated {
            session_id: parent_session_id.to_owned(),
            workflow_id: workflow_id.to_owned(),
            state: state.to_owned(),
        });
    }

    #[must_use]
    pub fn is_swarm_worker(&self, session_id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|s| s.meta.swarm_member_id.is_some())
    }

    /// Unified orchestrated-child gate: true for BOTH Stage 2 durable Tier B
    /// subagent children and Stage 3 Cowboy-hosted Swarm workers. Coordinator
    /// sessions NEVER carry `swarm_member_id` and return `false`.
    #[must_use]
    pub fn is_orchestrated_child(&self, session_id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|s| s.meta.is_orchestrated_child())
    }

    /// Attach any pre-persisted Stage 2 subagent or Stage 3 swarm worker identity
    /// and launch policy from Hub settings onto `meta` BEFORE `project_new_session`
    /// inserts the session or broadcasts `SessionUpdated`. This prevents emitting
    /// temporary root sidebar entries without ever sending destructive
    /// `SessionRemoved` frames for live child sessions.
    pub(super) fn apply_persisted_child_identity(&self, meta: &mut crate::model::SessionMeta) {
        if meta.swarm_member_id.is_none() {
            let ident_key = format!("{SESSION_SWARM_IDENTITY_PREFIX}{}", meta.id);
            if let Some(ident) = self
                .setting(&ident_key)
                .and_then(|value| serde_json::from_value::<PersistedSwarmIdentity>(value).ok())
            {
                let policy_key = format!("{SESSION_SWARM_POLICY_PREFIX}{}", meta.id);
                let policy = self
                    .setting(&policy_key)
                    .and_then(|value| serde_json::from_value::<SwarmLaunchPolicy>(value).ok());
                meta.swarm_id = Some(ident.swarm_id);
                meta.swarm_coordinator_id = Some(ident.coordinator_session_id);
                meta.swarm_member_id = Some(ident.member_id);
                meta.swarm_member_name = Some(ident.member_name);
                meta.swarm_policy = policy;
            }
        }
        if meta.subagent_parent_id.is_none() {
            let parent_key = format!("{SESSION_SUBAGENT_PARENT_PREFIX}{}", meta.id);
            if let Some(parent_id) = self
                .setting(&parent_key)
                .and_then(|value| value.as_str().map(str::to_owned))
                .filter(|s| !s.is_empty())
            {
                let policy_key = format!("{SESSION_SUBAGENT_POLICY_PREFIX}{}", meta.id);
                let policy = self
                    .setting(&policy_key)
                    .and_then(|value| serde_json::from_value::<SubagentLaunchPolicy>(value).ok());
                meta.subagent_parent_id = Some(parent_id);
                meta.subagent_policy = policy;
            }
        }
        if meta.workflow_agent_id.is_none() {
            let ident_key = format!("{SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX}{}", meta.id);
            if let Some(ident) = self.setting(&ident_key).and_then(|value| {
                serde_json::from_value::<PersistedWorkflowAgentIdentity>(value).ok()
            }) {
                let policy_key = format!("{SESSION_WORKFLOW_AGENT_POLICY_PREFIX}{}", meta.id);
                let policy = self.setting(&policy_key).and_then(|value| {
                    serde_json::from_value::<WorkflowAgentLaunchPolicy>(value).ok()
                });
                meta.workflow_id = Some(ident.workflow_id);
                meta.workflow_parent_id = Some(ident.parent_session_id);
                meta.workflow_agent_id = Some(ident.agent_id);
                meta.workflow_agent_policy = policy;
            }
        }
    }

    /// Persist and project Stage 4 workflow child agent identity & trusted
    /// launch policy onto `session_id` before launching the child worker.
    pub fn set_workflow_agent_identity(&self, session_id: &str, policy: WorkflowAgentLaunchPolicy) {
        let ident = PersistedWorkflowAgentIdentity {
            workflow_id: policy.workflow_id.clone(),
            parent_session_id: policy.parent_session_id.clone(),
            agent_id: policy.agent_id.clone(),
        };
        self.set_setting(
            format!("{SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX}{session_id}"),
            serde_json::to_value(&ident).unwrap_or(serde_json::Value::Null),
        );
        self.set_setting(
            format!("{SESSION_WORKFLOW_AGENT_POLICY_PREFIX}{session_id}"),
            serde_json::to_value(&policy).unwrap_or(serde_json::Value::Null),
        );
        let mut sessions = self.inner.sessions.lock();
        if let Some(s) = sessions.get_mut(session_id) {
            s.meta.workflow_id = Some(ident.workflow_id);
            s.meta.workflow_parent_id = Some(ident.parent_session_id);
            s.meta.workflow_agent_id = Some(ident.agent_id);
            s.meta.workflow_agent_policy = Some(policy);
        }
    }

    /// Restore persisted `session_workflow_agent_identity:` and
    /// `session_workflow_agent_policy:` onto live sessions at Controller boot.
    pub fn restore_workflow_agent_identities(&self) {
        let sessions = self.session_list();
        for meta in &sessions {
            let ident_key = format!("{SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX}{}", meta.id);
            let Some(ident) = self.setting(&ident_key).and_then(|value| {
                serde_json::from_value::<PersistedWorkflowAgentIdentity>(value).ok()
            }) else {
                continue;
            };
            let policy_key = format!("{SESSION_WORKFLOW_AGENT_POLICY_PREFIX}{}", meta.id);
            let policy = self
                .setting(&policy_key)
                .and_then(|value| serde_json::from_value::<WorkflowAgentLaunchPolicy>(value).ok());
            let mut guard = self.inner.sessions.lock();
            if let Some(s) = guard.get_mut(&meta.id) {
                s.meta.workflow_id = Some(ident.workflow_id);
                s.meta.workflow_parent_id = Some(ident.parent_session_id);
                s.meta.workflow_agent_id = Some(ident.agent_id);
                s.meta.workflow_agent_policy = policy;
            }
        }
    }

    /// Reconcile restored Hub sessions against authoritative durable
    /// `workflow_agents` rows at startup (fail-closed).
    pub fn reconcile_workflow_agent_identities(
        &self,
        durable: &[(String, WorkflowAgentLaunchPolicy)],
    ) {
        let map: std::collections::HashMap<&str, &WorkflowAgentLaunchPolicy> = durable
            .iter()
            .map(|(sid, policy)| (sid.as_str(), policy))
            .collect();
        let mut guard = self.inner.sessions.lock();
        for session in guard.values_mut() {
            if let Some(&policy) = map.get(session.meta.id.as_str()) {
                session.meta.workflow_id = Some(policy.workflow_id.clone());
                session.meta.workflow_parent_id = Some(policy.parent_session_id.clone());
                session.meta.workflow_agent_id = Some(policy.agent_id.clone());
                session.meta.workflow_agent_policy = Some(policy.clone());
            } else if session.meta.workflow_agent_id.is_some() {
                session.meta.workflow_agent_policy = None;
                session.meta.closing = true;
            }
        }
    }

    #[must_use]
    pub fn is_workflow_agent(&self, session_id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|s| s.meta.workflow_agent_id.is_some())
    }

    /// Persist and project Stage 3 Swarm worker identity & trusted launch
    /// policy onto `session_id` (must be called before registering/launching the
    /// worker). Never call this on a Swarm Coordinator session! The worker is
    /// also a durable subagent of its Coordinator.
    pub fn set_swarm_identity(&self, session_id: &str, policy: SwarmLaunchPolicy) {
        let ident = PersistedSwarmIdentity {
            swarm_id: policy.swarm_id.clone(),
            coordinator_session_id: policy.coordinator_session_id.clone(),
            member_id: policy.member_id.clone(),
            member_name: policy.member_name.clone(),
        };
        self.set_setting(
            format!("{SESSION_SWARM_IDENTITY_PREFIX}{session_id}"),
            serde_json::to_value(&ident).unwrap_or(serde_json::Value::Null),
        );
        self.set_setting(
            format!("{SESSION_SWARM_POLICY_PREFIX}{session_id}"),
            serde_json::to_value(&policy).unwrap_or(serde_json::Value::Null),
        );
        self.set_setting(
            format!("{SESSION_SUBAGENT_PARENT_PREFIX}{session_id}"),
            serde_json::json!(&policy.coordinator_session_id),
        );
        let mut sessions = self.inner.sessions.lock();
        if let Some(s) = sessions.get_mut(session_id) {
            s.meta.subagent_parent_id = Some(policy.coordinator_session_id.clone());
            s.meta.swarm_id = Some(ident.swarm_id);
            s.meta.swarm_coordinator_id = Some(ident.coordinator_session_id);
            s.meta.swarm_member_id = Some(ident.member_id);
            s.meta.swarm_member_name = Some(ident.member_name);
            s.meta.swarm_policy = Some(policy);
        }
    }

    /// Restore persisted `session_swarm_identity:` and `session_swarm_policy:`
    /// onto live worker sessions at Controller boot so fail-closed launch
    /// checks, sidebar filtering, and external prompt gates survive restarts.
    pub fn restore_swarm_identities(&self) {
        let sessions = self.session_list();
        for meta in &sessions {
            let ident_key = format!("{SESSION_SWARM_IDENTITY_PREFIX}{}", meta.id);
            let Some(ident) = self
                .setting(&ident_key)
                .and_then(|value| serde_json::from_value::<PersistedSwarmIdentity>(value).ok())
            else {
                continue;
            };
            let policy_key = format!("{SESSION_SWARM_POLICY_PREFIX}{}", meta.id);
            let policy = self
                .setting(&policy_key)
                .and_then(|value| serde_json::from_value::<SwarmLaunchPolicy>(value).ok());
            let mut guard = self.inner.sessions.lock();
            if let Some(s) = guard.get_mut(&meta.id) {
                s.meta.swarm_id = Some(ident.swarm_id);
                s.meta.swarm_coordinator_id = Some(ident.coordinator_session_id);
                s.meta.swarm_member_id = Some(ident.member_id);
                s.meta.swarm_member_name = Some(ident.member_name);
                s.meta.swarm_policy = policy;
            }
        }
    }

    /// Persist and project Tier B durable subagent parent & trusted launch policy
    /// onto `session_id` (must be called before launching the child worker).
    pub fn set_subagent_identity(
        &self,
        session_id: &str,
        parent_session_id: String,
        policy: SubagentLaunchPolicy,
    ) {
        self.set_setting(
            format!("{SESSION_SUBAGENT_PARENT_PREFIX}{session_id}"),
            serde_json::json!(&parent_session_id),
        );
        self.set_setting(
            format!("{SESSION_SUBAGENT_POLICY_PREFIX}{session_id}"),
            serde_json::to_value(&policy).unwrap_or(serde_json::Value::Null),
        );
        let mut sessions = self.inner.sessions.lock();
        if let Some(s) = sessions.get_mut(session_id) {
            s.meta.subagent_parent_id = Some(parent_session_id);
            s.meta.subagent_policy = Some(policy);
        }
    }

    /// Restore persisted `session_subagent_parent:` and `session_subagent_policy:`
    /// onto live sessions at Controller boot so fail-closed launch checks and
    /// external prompt gates survive restarts.
    pub fn restore_subagent_identities(&self) {
        let sessions = self.session_list();
        for meta in &sessions {
            let parent_key = format!("{SESSION_SUBAGENT_PARENT_PREFIX}{}", meta.id);
            let Some(parent_id) = self
                .setting(&parent_key)
                .and_then(|value| value.as_str().map(str::to_owned))
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let policy_key = format!("{SESSION_SUBAGENT_POLICY_PREFIX}{}", meta.id);
            let policy = self
                .setting(&policy_key)
                .and_then(|value| serde_json::from_value::<SubagentLaunchPolicy>(value).ok());
            let mut guard = self.inner.sessions.lock();
            if let Some(s) = guard.get_mut(&meta.id) {
                s.meta.subagent_parent_id = Some(parent_id);
                s.meta.subagent_policy = policy;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagent_start_lease_is_reference_counted_for_concurrent_callers() {
        let hub = Hub::new();
        assert!(!hub.has_subagent_start_in_flight("child-1"));
        let l1 = hub.acquire_subagent_start_lease("child-1");
        let l2 = hub.acquire_subagent_start_lease("child-1");
        assert!(hub.has_subagent_start_in_flight("child-1"));
        drop(l2);
        assert!(
            hub.has_subagent_start_in_flight("child-1"),
            "dropping concurrent loser lease must keep active winner lease held"
        );
        drop(l1);
        assert!(!hub.has_subagent_start_in_flight("child-1"));
    }

    /// Ratchet test: forbids raw `is_subagent_child(` or `subagent_parent_id.is_some()` /
    /// `subagent_parent_id.is_none()` child-gate checks outside `is_orchestrated_child` and
    /// Stage 2 subagent-specific modules so Stage 2 and Stage 3 child gates can never drift.
    #[test]
    fn orchestrated_child_gate_ratchet_forbids_raw_subagent_only_guards() {
        let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let allowlisted_suffixes = [
            "components/store/src/model.rs",
            "src/core/hub_subagents.rs",
            "components/server-runtime/src/server/subagents.rs",
            "components/server-runtime/src/server/subagents/reconcile.rs",
        ];
        let forbidden = [
            "is_subagent_child(",
            "subagent_parent_id.is_some()",
            "subagent_parent_id.is_none()",
        ];
        let mut stack = vec![manifest_dir.join("src"), manifest_dir.join("components")];
        let mut violations = Vec::new();
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if path.file_name().and_then(|n| n.to_str()) == Some("target") {
                        continue;
                    }
                    stack.push(path);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let rel = path
                    .strip_prefix(manifest_dir)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                if allowlisted_suffixes.iter().any(|s| rel == *s) {
                    continue;
                }
                let Ok(content) = std::fs::read_to_string(&path) else {
                    continue;
                };
                for (lineno, line) in content.lines().enumerate() {
                    let trimmed = line.trim_start();
                    if trimmed.starts_with("//") {
                        continue;
                    }
                    for pat in forbidden {
                        if line.contains(pat) {
                            violations.push(format!("{rel}:{}: {trimmed}", lineno + 1));
                        }
                    }
                }
            }
        }
        assert!(
            violations.is_empty(),
            "Found raw subagent-only gate checks outside allowlist; use `is_orchestrated_child` instead:\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn a_swarm_worker_registers_hidden_and_needs_its_policy_to_launch() {
        use crate::core::{Hub, SessionOrigin, SessionRegistration};
        use crate::runtime_wire::SwarmLaunchPolicy;
        let hub = Hub::new();
        let policy = SwarmLaunchPolicy {
            swarm_id: "swm-1".into(),
            coordinator_session_id: "coord-1".into(),
            member_id: "mem-1".into(),
            member_name: "alpha".into(),
            depth: 1,
            enable_write_tools: false,
            enable_mcp_tools: false,
        };
        // Pre-seed swarm identity before session registration: creation must
        // attach identity atomically and emit NEITHER SessionUpdated NOR SessionRemoved.
        hub.set_swarm_identity("sess-ghost", policy);
        let mut rx = hub.subscribe();
        hub.create_session(SessionRegistration {
            id: "sess-ghost".into(),
            provider: "antigravity".into(),
            provider_version: "1.0.0".into(),
            provider_generation_digest: "sha256:test".into(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".into(),
            title: "ghost".into(),
            origin: SessionOrigin::Api,
            system: false,
            owner_user_id: Some("u1".into()),
            owner_username: Some("u1".into()),
        });
        assert!(
            rx.try_recv().is_err(),
            "pre-seeded swarm child must emit neither SessionUpdated nor destructive SessionRemoved"
        );
        assert!(
            hub.session_list_for_client(|_| true)
                .iter()
                .all(|s| s.id != "sess-ghost"),
            "swarm child must stay hidden from client root session list"
        );

        let mut meta = hub
            .session_info("sess-ghost")
            .expect("session present")
            .meta;
        assert_eq!(meta.subagent_parent_id.as_deref(), Some("coord-1"));
        meta.swarm_policy = None;
        assert!(meta.require_runtime_launch().is_err());
    }
}
