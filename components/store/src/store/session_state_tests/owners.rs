// State parts: 1 transfer and shared guards, 2 details, 3 binding,
// 4 delivery, 5 views, 6 cleanup. A part owns review of each use,
// including false positives and indirect calls in other components.
// Review changed sites before accepting a different signature.
pub(super) const PREFIXES: &str = "
4 D01 delegation_task:
2 D02 session_capabilities:
2 D03 session_config_revert:
2 D04 session_context_carrier:
2 D05 session_context_paid_consent:
2 D06 session_context_rollover:
2 D07 session_continued_from:
4 D08 session_created_by:
4 D09 session_delivery_policy:
2 D10 session_handoff_resumed:
4 D11 session_in_flight_prompts:
2 D12 session_mcp_default:
2 D13 session_owner_turn_lost:
3 D14 session_provider_auto_update:
2 D15 session_review_effort:
2 D16 session_sidebar_detached:
4 D17 session_sol_delegation_delivery:
4 D18 session_sol_delegation:
4 D19 session_sol_delegation_refusals:
2 D20 session_spawned_from:
2 D21 session_startup_history:
2 D22 session_subagent_parent:
2 D23 session_subagent_policy:
2 D24 session_swarm_identity:
2 D25 session_swarm_policy:
2 D26 session_tools:
2 D27 session_trigger:
2 D28 session_turn_budget:
4 D29 session_turn_grants:
3 D30 session_uncertain_effect_ack:
2 D31 session_workflow_agent_identity:
2 D32 session_workflow_agent_policy:
3 B01 session_cleared_native:
3 B02 session_provider_reload_rollback:
3 B03 session_provider_auth_recovery:
3 B04 session_provider_update_when_idle:
3 B05 session_mcp_bindings:
2 receipt session_context:
2 receipt session_fork:
";

// Part, repository path, site count and ordered checksum.
pub(super) const FILES: &str = include_str!("files.txt");
