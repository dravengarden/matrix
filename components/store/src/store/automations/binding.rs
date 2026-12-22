//! What a revision may run as, and the one verifier of it. A revision carries
//! its own copy, so later changes of the Agent never change what was approved.
use super::{AutomationRevisionRecord, StageRevisionInput};
use crate::store::reader_floor::AgentRevision;
use anyhow::{Context as _, Result, ensure};
use matrix_wire::automations::{
    ResolvedPlacementV1, binding::AutomationBindingV1, capture::build_canonical_bundle,
    compute_placement_bound_definition_digest,
};
use serde::{Deserialize, Serialize};

#[derive(Debug)]
pub struct BindingRefused(String);
impl std::fmt::Display for BindingRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "automation_binding_refused: {}", self.0)
    }
}
impl std::error::Error for BindingRefused {}

pub fn refused(error: &anyhow::Error) -> bool {
    error.is::<BindingRefused>()
}

/// The immutable grant of a revision that is bound to an Agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BindingCopy {
    pub payload: String,
    pub digest: String,
    pub agent_id: String,
    /// The Agent revision that holds exactly `agent`. It differs from `source`
    /// if the grant is narrower than the Agent; then it is a private one.
    pub agent_revision: i64,
    pub source: i64,
    pub agent: AgentRevision,
}

fn verify(r: &AutomationRevisionRecord, row: &BindingCopy) -> Result<()> {
    let binding = AutomationBindingV1::parse(&row.payload)?;
    ensure!(
        binding.owner_user_id == r.owner_user_id
            && binding.revision_id == r.id
            && binding.automation_id == r.automation_id
            && binding.agent_id == row.agent_id
            && binding.agent_revision == row.agent_revision,
        "snapshot scope mismatch"
    );
    let agent = row.agent.clone();
    ensure!(
        agent.unattended_eligible
            && agent.concurrency > 0
            && agent.runtime == binding.runtime
            && agent.backend_id == binding.backend_id
            && agent.account_id == binding.account_id
            && agent.model.is_null()
            && agent.effort.is_null()
            && agent.tools.is_empty()
            && agent.mcp_bindings.is_empty()
            && agent.skills.is_empty()
            && agent.override_policy.is_empty()
            && agent.budgets.is_empty()
            && serde_json::Value::Object(agent.placement)
                == serde_json::to_value(&binding.placement)?,
        "immutable Agent mismatch"
    );
    let captured = build_canonical_bundle(
        serde_json::from_str(&r.context_files_json)?,
        matrix_wire::automations::spec::ValidationPolicy::default(),
    )?;
    ensure!(
        // Stored quota size also includes metadata and the operation hash.
        i64::try_from(captured.bundle_bytes)? <= r.bundle_bytes
            && captured.definition_digest == r.bundle_definition_digest
            && captured.context_tree_digest == r.context_tree_digest
            && captured.canonical_config_json == r.canonical_config_json
            && captured.prompt_text == r.prompt_text
            && captured.pinned_files
                == serde_json::from_str::<std::collections::BTreeMap<String, String>>(
                    &r.pinned_files_json
                )?
            && captured.spec.agent.execution_profile.as_str() == r.execution_profile,
        "automation capture mismatch"
    );
    let placement = ResolvedPlacementV1 {
        execution_machine_id: r.execution_machine_id.clone(),
        execution_machine_fingerprint: r.execution_machine_fingerprint.clone(),
        runtime_machine_id: r.runtime_machine_id.clone(),
        runtime_machine_fingerprint: r.runtime_machine_fingerprint.clone(),
        workspace_id: r.workspace_id.clone(),
        workspace_canonical_path: r.workspace_canonical_path.clone(),
        provider_id: r.provider_id.clone(),
        provider_account_id: r.provider_account_id.clone(),
        pinned_runtime_id: r.pinned_runtime_id.clone(),
        pinned_exec_sha256: r.pinned_exec_sha256.clone(),
    };
    binding.check_launch(&placement, &captured.spec.agent)?;
    let legacy = compute_placement_bound_definition_digest(
        &captured.definition_digest,
        &captured.context_tree_digest,
        &placement,
    );
    let (snapshot, definition) = binding.digests(&legacy)?;
    ensure!(
        snapshot == row.digest && definition == r.definition_digest,
        "binding digest mismatch"
    );
    Ok(())
}

fn snapshot(
    input: &StageRevisionInput,
    automation: &str,
    revision: &str,
    id: &str,
    number: i64,
) -> Result<(String, String, String)> {
    let spec: matrix_wire::automations::spec::AutomationSpecV1 =
        serde_json::from_str(&input.canonical_config_json)?;
    let backend = cowboy_provider_sdk::backend::legacy_backend(&input.provider_id)
        .context("unknown_backend")?;
    let placement = ResolvedPlacementV1 {
        execution_machine_id: input.execution_machine_id.clone(),
        execution_machine_fingerprint: input.execution_machine_fingerprint.clone(),
        runtime_machine_id: input.runtime_machine_id.clone(),
        runtime_machine_fingerprint: input.runtime_machine_fingerprint.clone(),
        workspace_id: input.workspace_id.clone(),
        workspace_canonical_path: input.workspace_canonical_path.clone(),
        provider_id: input.provider_id.clone(),
        provider_account_id: input.provider_account_id.clone(),
        pinned_runtime_id: input.pinned_runtime_id.clone(),
        pinned_exec_sha256: input.pinned_exec_sha256.clone(),
    };
    let payload=serde_json::json!({
        "schema":1,"owner_user_id":input.owner_user_id,"automation_id":automation,"revision_id":revision,
        "agent_id":id,"agent_revision":number,"backend_id":backend,"runtime":backend.split_once('.').context("unknown_backend")?.0,
        "account_id":input.provider_account_id,"placement":placement,"model":null,"effort":null,"preset":spec.agent.preset,
        "tools":[],"mcp_bindings":[],"skills":spec.agent.skills,"constraints":{},"execution_profile":spec.agent.execution_profile,
        "read_confinement":spec.agent.read_confinement,"session_mode":spec.agent.session_mode
    }).to_string();
    let binding = AutomationBindingV1::parse(&payload)?;
    binding.check_launch(&placement, &spec.agent)?;
    let (digest, definition) = binding.digests(&input.definition_digest)?;
    Ok((payload, digest, definition))
}

fn project(original: &AgentRevision, payload: &str) -> Result<AgentRevision> {
    original.validate()?;
    let b = AutomationBindingV1::parse(payload)?;
    let placement = serde_json::to_value(&b.placement)?;
    ensure!(
        original.unattended_eligible
            && original.runtime == b.runtime
            && original.backend_id == b.backend_id
            && original.account_id == b.account_id
            && original.tools.is_empty()
            && original.skills.is_empty()
            && original.mcp_bindings.is_empty()
            && original.budgets.is_empty()
            && original
                .override_policy
                .keys()
                .all(|k| matches!(k.as_str(), "preset" | "allow_session_override"))
            && (original.placement.is_empty()
                || serde_json::Value::Object(original.placement.clone()) == placement),
        "automation_binding_refused"
    );
    let mut d = original.clone();
    d.model = serde_json::Value::Null;
    d.effort = serde_json::Value::Null;
    d.override_policy.clear();
    d.placement = serde_json::from_value(placement)?;
    Ok(d)
}

/// Revisions from here on are private: interactive ones count up, and these
/// count down from the largest integer that the canonical wire can carry.
pub const PRIVATE_REVISIONS: i64 = 4_503_599_627_370_496;

/// The grant for a new revision, and the definition digest that covers it.
/// `private` is the number to use if the Agent itself grants more than that.
pub fn bind(
    input: &StageRevisionInput,
    automation: &str,
    revision: &str,
    agent_id: &str,
    (source, agent): (i64, &AgentRevision),
    private: i64,
) -> Result<(BindingCopy, String)> {
    let (payload, ..) = snapshot(input, automation, revision, agent_id, source)?;
    let projected = project(agent, &payload)?;
    let number = if projected == *agent { source } else { private };
    ensure!(
        source < PRIVATE_REVISIONS && (number == source || number >= PRIVATE_REVISIONS),
        "revision exhausted"
    );
    let (payload, digest, definition) = snapshot(input, automation, revision, agent_id, number)?;
    let copy = BindingCopy {
        payload,
        digest,
        agent_id: agent_id.into(),
        agent_revision: number,
        source,
        agent: projected,
    };
    Ok((copy, definition))
}

/// Whether `revision` may be approved or run. `placed` is the host's own
/// placement policy, which holds for unbound revisions too.
pub fn check_grant(
    revision: &AutomationRevisionRecord,
    copy: Option<&BindingCopy>,
    placed: bool,
) -> Result<()> {
    let refuse = |reason: String| Err(BindingRefused(reason).into());
    if !placed {
        return refuse("runtime placement refused".into());
    }
    match copy {
        None if revision.definition_digest.starts_with("sha256:") => Ok(()),
        Some(copy) if revision.definition_digest.starts_with("v2:sha256:") => {
            verify(revision, copy).or_else(|error| refuse(error.to_string()))
        }
        _ => refuse("missing, unexpected or unsupported binding".into()),
    }
}

pub fn refuse(reason: &str) -> anyhow::Error {
    BindingRefused(reason.into()).into()
}

#[cfg(test)]
mod tests {
    use super::super::ApprovalStatus;
    use super::super::fixtures::{NOW, agent, stage_input};
    use super::*;

    fn revision(input: &StageRevisionInput, definition: String) -> AutomationRevisionRecord {
        AutomationRevisionRecord {
            id: "arev-1".into(),
            automation_id: "auto-1".into(),
            owner_user_id: input.owner_user_id.clone(),
            revision_seq: 1,
            approval_status: ApprovalStatus::Pending,
            definition_digest: definition,
            bundle_definition_digest: input.bundle_definition_digest.clone(),
            context_tree_digest: input.context_tree_digest.clone(),
            bundle_bytes: input.bundle_bytes,
            canonical_config_json: input.canonical_config_json.clone(),
            prompt_text: input.prompt_text.clone(),
            context_files_json: input.context_files_json.clone(),
            pinned_files_json: input.pinned_files_json.clone(),
            execution_machine_id: input.execution_machine_id.clone(),
            execution_machine_fingerprint: input.execution_machine_fingerprint.clone(),
            runtime_machine_id: input.runtime_machine_id.clone(),
            runtime_machine_fingerprint: input.runtime_machine_fingerprint.clone(),
            workspace_id: input.workspace_id.clone(),
            workspace_canonical_path: input.workspace_canonical_path.clone(),
            pinned_runtime_id: None,
            pinned_exec_sha256: None,
            execution_profile: input.execution_profile.clone(),
            provider_id: input.provider_id.clone(),
            provider_account_id: input.provider_account_id.clone(),
            staged_by_session_id: None,
            approved_by_user_id: None,
            approved_at_ms: None,
            rejected_by_user_id: None,
            rejected_at_ms: None,
            created_at_ms: NOW,
        }
    }

    #[test]
    fn a_grant_holds_only_for_exactly_what_was_bound() {
        let input = stage_input("u1", "bound", "op", &serde_json::json!({"kind": "manual"}));
        let whole = agent();
        let bound = (3, &whole);
        let (copy, definition) =
            bind(&input, "auto-1", "arev-1", "g", bound, PRIVATE_REVISIONS).unwrap();
        // The Agent has a model and a preset, so the grant is a private one.
        assert_eq!((copy.source, copy.agent_revision), (3, PRIVATE_REVISIONS));
        assert!(copy.agent.model.is_null() && copy.agent.override_policy.is_empty());
        let good = revision(&input, definition);
        check_grant(&good, Some(&copy), true).unwrap();
        let again = (4, &copy.agent);
        let (same, _) = bind(&input, "auto-1", "arev-1", "g", again, PRIVATE_REVISIONS).unwrap();
        assert_eq!((same.source, same.agent_revision), (4, 4));

        let refused = |r: &AutomationRevisionRecord, copy: Option<&BindingCopy>, placed| {
            super::refused(&check_grant(r, copy, placed).unwrap_err())
        };
        assert!(refused(&good, Some(&copy), false), "the host's own policy");
        assert!(refused(&good, None, true), "a missing binding");
        let edits: [fn(&mut AutomationRevisionRecord); 6] = [
            |r| r.id = "arev-2".into(),
            |r| r.owner_user_id = "u2".into(),
            |r| r.prompt_text = "Do more".into(),
            |r| r.provider_account_id = Some("acct-2".into()),
            |r| r.runtime_machine_id = "ovh".into(),
            |r| r.definition_digest = "v2:sha256:0".into(),
        ];
        for (at, edit) in edits.iter().enumerate() {
            let mut changed = good.clone();
            edit(&mut changed);
            assert!(refused(&changed, Some(&copy), true), "change {at}");
        }
        let edits: [fn(&mut BindingCopy); 5] = [
            |copy| copy.payload = "{}".into(),
            |copy| copy.digest = "sha256:0".into(),
            |copy| copy.agent_id = "other".into(),
            |copy| copy.agent.tools = vec!["shell".into()],
            |copy| copy.agent.unattended_eligible = false,
        ];
        for (at, edit) in edits.iter().enumerate() {
            let mut changed = copy.clone();
            edit(&mut changed);
            assert!(refused(&good, Some(&changed), true), "copy {at}");
        }
        // Without a binding only the older kind of digest is valid.
        let plain = revision(&input, input.definition_digest.clone());
        check_grant(&plain, None, true).unwrap();
        assert!(refused(&plain, Some(&copy), true));
        assert!(refused(&plain, None, false));

        let mut attended = agent();
        attended.unattended_eligible = false;
        let bound = (3, &attended);
        assert!(bind(&input, "auto-1", "arev-1", "g", bound, PRIVATE_REVISIONS).is_err());
    }
}
