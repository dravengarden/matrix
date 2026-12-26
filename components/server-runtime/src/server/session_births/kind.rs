//! Facts owned by the five callers. They decide neither placement nor account
//! admission. Only a child whose own work is present can import that work.
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    core::{SessionMeta, SessionRegistration},
    model::settings_keys as keys,
    session_import::{Refusal, StoredSession},
    store::{
        Store,
        experiments::{AssignmentSource, ExposureState},
        session_marks::births::Plan,
    },
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Kind {
    Call {
        call: String,
    },
    Workflow {
        workflow: String,
        agent: String,
    },
    Experiment {
        operation: String,
        experiment: String,
        arm: String,
    },
    System {
        operation: String,
    },
    Local {
        operation: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Facts {
    kind: Kind,
    owner: Option<String>,
    account: String,
    machine: String,
    cwd: String,
    binding: Option<crate::execution_environment::ExecutionBinding>,
    generation: String,
}

impl Kind {
    fn work(&self) -> Option<(&'static str, &str)> {
        match self {
            Self::Call { call } => Some(("managed_call", call)),
            Self::Workflow { agent, .. } => Some(("workflow", agent)),
            _ => None,
        }
    }

    pub(super) fn key(&self) -> Result<String> {
        let (kind, id) = match self {
            Self::System { operation } => ("system", operation),
            Self::Local { operation } => ("local", operation),
            Self::Experiment { operation, .. } => ("experiment", operation),
            Self::Call { call } => ("call", call),
            Self::Workflow { workflow, agent } => {
                ensure!(!workflow.trim().is_empty(), "missing workflow");
                // Agent IDs are unique across workflows.
                ("workflow", agent)
            }
        };
        ensure!(!id.trim().is_empty(), "missing creation key");
        Ok(format!("{kind}/{id}"))
    }

    /// Caller inputs survive changes to defaults and installed plugins.
    /// The resolved binding and plugin digest belong to the pinned plan.
    pub(super) fn request(&self, new: &super::New<'_>) -> Result<Value> {
        let r = new.registration;
        self.validate(r, new.prompt.is_some())?;
        Ok(serde_json::json!({
            "kind": self, "owner": r.owner_user_id, "account": r.provider_account_id.as_str(),
            "machine": r.machine_id, "cwd": r.cwd, "workspace": r.workspace_id,
            "prompt": new.prompt, "caller": new.caller, "title": new.seed.title,
            "drafts": new.seed.drafts, "preferences": new.seed.preferences, "by_owner": new.seed.by_owner,
            "inherit": new.seed.inherit.as_deref().map(|(source, target)|(&source.id,target)),
            "source": new.inheritance.map(|v|(&v.source_session_id,v.delegated)),
        }))
    }

    fn validate(&self, registration: &SessionRegistration, prompt: bool) -> Result<()> {
        ensure!(
            registration.provider == "codex",
            "only Codex may begin at an actor"
        );
        ensure!(
            matches!(self, Self::System { .. }) == registration.system,
            "wrong session kind"
        );
        if matches!(self, Self::Local { .. }) {
            ensure!(
                registration.machine_id == "local" && registration.execution_binding.is_none(),
                "not a local session"
            );
            ensure!(
                registration.provider_account_id.is_default() || !prompt,
                "named_account_requires_enrolled_runtime"
            );
        }
        ensure!(self.work().is_none() || !prompt, "WORK owns child prompts");
        Ok(())
    }

    pub(super) fn facts(&self, registration: &SessionRegistration, plan: &Plan) -> Result<Value> {
        self.validate(registration, plan.prompt.is_some())?;
        Ok(serde_json::to_value(Facts {
            kind: self.clone(),
            owner: registration.owner_user_id.clone(),
            account: registration.provider_account_id.as_str().to_owned(),
            machine: registration.machine_id.clone(),
            cwd: registration.cwd.clone(),
            binding: registration.execution_binding.clone(),
            generation: registration.provider_generation_digest.clone(),
        })?)
    }
}

/// Returns the managed-child flag for the actor. Check all facts again after
/// registration, including on recovery before the managed Hub view exists.
pub(crate) async fn check(
    store: &Store,
    stored: &mut StoredSession,
    meta: &SessionMeta,
    facts: Value,
) -> Result<bool> {
    let refused = || super::Stays(vec![Refusal::Hub("birth_registration")]);
    let facts: Facts = serde_json::from_value(facts).with_context(refused)?;
    // Store errors must reach the retry loop without a permanent Stays.
    let assignments = if matches!(facts.kind, Kind::Experiment { .. }) {
        store
            .list_session_experiment_assignments(&stored.id)
            .await?
    } else {
        Vec::new()
    };
    let work = if facts.kind.work().is_some() {
        #[cfg(test)]
        crate::store::preferences::faults::hit("read birth work")?;
        store.session_work(&stored.id).await?
    } else {
        Vec::new()
    };
    let verify = || -> Result<bool> {
        ensure!(
            meta.provider == "codex"
                && stored.providers.iter().all(|v| v == "codex")
                && stored.columns.get("provider").and_then(Value::as_str) == Some("codex")
                && meta.id == stored.id
                && facts.owner == meta.owner_user_id
                && facts.account == meta.provider_account_id.as_str()
                && facts.machine == meta.machine_id
                && facts.cwd == meta.cwd
                && facts.binding == meta.execution_binding
                && facts.generation == meta.provider_generation_digest,
            "registration differs from its birth"
        );
        let system = matches!(facts.kind, Kind::System { .. });
        ensure!(
            meta.system == system
                && stored.columns.get("system").and_then(Value::as_i64) == Some(i64::from(system)),
            "system identity differs"
        );
        if let Kind::Experiment {
            experiment, arm, ..
        } = &facts.kind
        {
            let rows = assignments;
            ensure!(
                rows.iter().any(|row| {
                    row.experiment_id == *experiment
                        && row.arm_id.as_ref() == Some(arm)
                        && row.agent_no == 1
                        && Some(row.session_created_at_ms) == meta.created_at_ms
                        && row.assignment_source == AssignmentSource::DebugPin
                        && row.exposure_state == ExposureState::AssignedPending
                }),
                "missing or fenced experiment assignment"
            );
        }
        if let Kind::Workflow { workflow, agent } = &facts.kind {
            let identity = stored
                .settings
                .get(keys::SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX)
                .context("missing workflow identity")?;
            ensure!(
                identity["workflow_id"] == *workflow && identity["agent_id"] == *agent,
                "workflow identity differs"
            );
        }
        if let Some((kind, id)) = facts.kind.work() {
            let rows = work;
            ensure!(
                rows.len() == 1
                    && rows[0].work_kind == kind
                    && rows[0].work_id == id
                    && rows[0].role == "participant"
                    && rows[0].stage == "active",
                "expected only this child's active work"
            );
            stored
                .open
                .retain(|reason| !matches!(reason, Refusal::Work(name) if name == kind));
        }
        Ok(matches!(facts.kind, Kind::Call { .. }))
    };
    verify().with_context(refused)
}
