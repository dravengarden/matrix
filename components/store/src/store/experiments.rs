//! Durable persistence, atomic enrollment, closed-vocabulary telemetry ledger,
//! and live `decision_rule_insitu_v1` evaluation for Cowboy session-level A/B
//! experimentation.

mod assignment;
#[cfg(test)]
mod assignment_tests;
mod ledger;
mod ledger_changes;
mod ledger_main;
#[cfg(test)]
mod ledger_tests;
mod ledger_users;
pub mod queries;
mod queries_metrics;
mod queries_proposals;
mod queries_store;
pub mod stats;
mod telemetry_types;
#[cfg(test)]
mod tests;
mod transitions;
pub mod types;

pub(in crate::store) use ledger::ExperimentTables;
pub use queries::{CommitProposalInput, CreateProposalInput, ExperimentMetricsReport};
pub(in crate::store) use queries::{enroll_session_in_tx_pg, enroll_session_in_tx_sqlite};
pub use stats::{
    ArmWindowStats, BOOTSTRAP_RESAMPLES, DECISION_RULE_INSITU_V1, DecisionPolicyParams,
    GuardrailEvaluation, InsituDecisionOutput, RatioSample, SrmSummary, VERDICT_DIAGNOSTIC,
    VERDICT_GO, VERDICT_HALT_SAFETY, VERDICT_INCONCLUSIVE, VERDICT_NO_GO, VERDICT_REDESIGN,
    bootstrap_mean_diff, bootstrap_ratio_of_means, clopper_pearson_upper, evaluate_insitu_v1_json,
    evaluate_operational_guardrail_window, percentile_u64, srm_pvalue_two_arm,
};
pub use types::{
    AllocationMode, ArmOverrides, ArmRole, ArmSpec, AssignmentSource, CachePolicyOverride,
    ContinuationPolicy, CowboyMcpOverride, DebugPinRequest, EXPERIMENT_SPEC_SCHEMA,
    EndpointReadiness, ExperimentActorKind, ExperimentAuditRecord,
    ExperimentDecisionSnapshotRecord, ExperimentLayer, ExperimentMcpCallFact,
    ExperimentPolicyFloors, ExperimentProposalRecord, ExperimentRecord, ExperimentRevisionRecord,
    ExperimentSpec, ExperimentState, ExposureState, FactBatchIngestResult, ForkPolicy,
    GuardrailsSpec, MAX_ARMS_PER_EXPERIMENT, MatrixMcpOverride, McpCallMode, McpCallStatus,
    McpDiscoverySource, McpPluginOverride, McpProducerKind, McpSafetyFlag, McpServerKind,
    MonitoringMode, PlannedCell, PreregistrationSpec, PrimaryDirection, PromptOverride,
    ProposalAction, ProposalState, SessionEnrollmentInput, SessionExperimentAdmission,
    SessionExperimentAssignmentRecord, TargetingSpec, WEIGHT_BPS_TOTAL, arm_capability_key,
    cowboy_mcp_catalog_digest, deterministic_bucket, inner_call_bucket,
    is_valid_cowboy_mcp_profile, matrix_surface_allowed_tools, matrix_surface_to_path,
    normalize_error_code, normalize_help_topic, normalize_inner_op, normalize_model_bucket,
    normalize_provider_bucket, normalize_tool_name, resolved_target_for_arm, salted_owner_hash,
    sha256_hex, valid_experiment_slug,
};
