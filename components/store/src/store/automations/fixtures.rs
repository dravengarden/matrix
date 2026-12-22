//! A valid automation and the Agent it can be bound to, for tests.
use serde_json::{Value, json};

use super::StageRevisionInput;
use crate::store::reader_floor::AgentRevision;
use matrix_wire::automations::{
    AUTOMATION_SCHEMA_V1, ResolvedPlacementV1, capture::build_canonical_bundle,
    compute_placement_bound_definition_digest, spec::ValidationPolicy,
};

pub const NOW: i64 = 1_700_000_000_000;

/// An unbound revision that runs Codex on the Machine `hawk`.
#[must_use]
pub fn stage_input(
    owner: &str,
    slug: &str,
    operation: &str,
    trigger: &Value,
) -> StageRevisionInput {
    let config = json!({
        "schema": AUTOMATION_SCHEMA_V1, "slug": slug, "title": "Report", "trigger": trigger,
        "target": {"machine": "hawk", "workspace": {"mode": "context_only"}},
        "agent": {
            "provider": "codex", "account": "acct-1", "execution_profile": "read_only_offline",
            "read_confinement": "strict_inputs",
        },
        "prompt": {"file": "PROMPT.md"},
    });
    let files = [
        ("automation.jsonc", config.to_string()),
        ("PROMPT.md", "Do work".into()),
    ];
    let files = files.map(|(name, text)| (name.to_owned(), text)).into();
    let bundle = build_canonical_bundle(files, ValidationPolicy::default()).unwrap();
    let mut input = StageRevisionInput {
        owner_user_id: owner.into(),
        operation_id: operation.into(),
        request_hash: format!("hash-{operation}"),
        existing_automation_id: None,
        slug: slug.into(),
        title: "Report".into(),
        description: String::new(),
        definition_digest: String::new(),
        bundle_definition_digest: bundle.definition_digest,
        context_tree_digest: bundle.context_tree_digest,
        bundle_bytes: i64::try_from(bundle.bundle_bytes).unwrap(),
        canonical_config_json: bundle.canonical_config_json,
        prompt_text: bundle.prompt_text,
        context_files_json: serde_json::to_string(&bundle.files).unwrap(),
        pinned_files_json: serde_json::to_string(&bundle.pinned_files).unwrap(),
        execution_machine_id: "hawk".into(),
        execution_machine_fingerprint: "sha256:fp".into(),
        runtime_machine_id: "hawk".into(),
        runtime_machine_fingerprint: "sha256:fp".into(),
        workspace_id: "ws-main".into(),
        workspace_canonical_path: "/srv/workspace".into(),
        pinned_runtime_id: None,
        pinned_exec_sha256: None,
        execution_profile: "read_only_offline".into(),
        provider_id: "codex".into(),
        provider_account_id: Some("acct-1".into()),
        staged_by_session_id: None,
        caller_placement: None,
        max_automations_per_owner: 64,
        max_pending_revisions_per_automation: 5,
        max_owner_bytes: 32 * 1024 * 1024,
        now_ms: NOW,
    };
    input.definition_digest = compute_placement_bound_definition_digest(
        &input.bundle_definition_digest,
        &input.context_tree_digest,
        &placement(&input),
    );
    input
}

#[must_use]
pub fn placement(input: &StageRevisionInput) -> ResolvedPlacementV1 {
    ResolvedPlacementV1 {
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
    }
}

/// An interactive Agent of the same Account, which grants more than a run may
/// use: a revision bound to it needs a private Agent revision.
#[must_use]
pub fn agent() -> AgentRevision {
    serde_json::from_value(json!({
        "runtime": "codex", "backend_id": "codex.openai", "account_id": "acct-1",
        "placement": {}, "model": "interactive-model", "effort": "high",
        "override_policy": {"preset": "codex/example"}, "tools": [], "mcp_bindings": [],
        "skills": [], "budgets": {}, "concurrency": 1, "roles": [], "unattended_eligible": true,
    }))
    .unwrap()
}
