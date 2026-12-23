//! The Machine host on top of the shared cowboy crate.
//!
//! The base modules this crate uses are re-exported at its root, grouped by
//! the base crate's own feature gates, so the moved code keeps addressing
//! them as crate::<module> while the surface it depends on stays explicit.

pub use cowboy::logs;
#[cfg(feature = "machine-host")]
pub use cowboy::session_workspace;
#[cfg(feature = "machine-host")]
pub mod account_admission;
#[cfg(feature = "machine-host")]
pub mod colocated_workspace;
#[cfg(all(
    any(test, feature = "test-support"),
    any(feature = "full", feature = "machine-host")
))]
pub use cowboy::test_fifo;
#[cfg(feature = "full")]
pub use cowboy::{
    acp, agent_model, agent_sink, artifacts, core, machine_control, observability, provider,
    provider_service, remote_runtime, store, telemetry_file, worker, worker_execution,
};
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use cowboy::{
    agent_mcp, automations, cgroup, claude_shell, code_buffer_read, config, deepseek_cache,
    deepseek_context, durable_state, execution_environment, execution_protocol, execution_relay,
    execution_target_environment, generation_retention, legacy_provider_release, machine_auth,
    machine_lanes, machine_protocol, machine_transport, managed_calls, matrix_policy_floor,
    mcp_binding, native_mcp_launch, operation_budget, otlp, owned_json, plugin_auth_probe,
    plugin_host, plugin_host_bundle, plugin_process, plugin_runtime_args, post_edit_inspect,
    project_environment, provider_account, provider_behavior, runtime_trace, runtime_wire,
    service_identity, session_deletion_admission, supply, telemetry_plugin, workspace_extensions,
    workspace_roots, wrap_up,
};
#[cfg(feature = "machine-host")]
pub use matrix_cli::machine_components;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_cli::machine_install;
/// The Controller's own reading of a Claude refusal, compiled here from the
/// same file: the store builds its account controls for the Controller only,
/// and its module list is part of the worker generation.
#[cfg(feature = "machine-host")]
#[path = "../../store/src/account_controls/claude_refusal.rs"]
pub mod claude_refusal;
#[cfg(feature = "machine-host")]
pub mod provider_usage_spool;

#[cfg(feature = "machine-host")]
pub mod background_commands;
#[cfg(feature = "machine-host")]
mod boot_identity;
#[cfg(feature = "machine-host")]
mod failure_signals;
#[cfg(feature = "machine-host")]
pub mod workflows;

#[cfg(feature = "machine-host")]
pub mod code_observer;
pub mod dialer;
#[cfg(feature = "machine-host")]
pub mod execution_host;
#[cfg(feature = "machine-host")]
pub mod launch_ledger;
#[cfg(feature = "machine-host")]
pub mod machine_broker;
#[cfg(feature = "machine-host")]
pub mod machine_browser;
#[cfg(feature = "machine-host")]
pub mod machine_cli;
#[cfg(feature = "machine-host")]
pub mod machine_code_plugins;
#[cfg(feature = "machine-host")]
pub mod machine_plugins;
#[cfg(feature = "machine-host")]
mod machine_state;
#[cfg(feature = "machine-host")]
pub mod memory_relay;
pub mod passthrough_policy;
pub mod peer_router;
pub mod peer_runtime;

#[cfg(all(test, target_os = "linux", feature = "machine-host"))]
mod cgroup_containment_tests;
#[cfg(all(test, feature = "full", feature = "machine-host"))]
mod machine_control_binding_tests;
#[cfg(all(test, feature = "full", feature = "machine-host"))]
mod machine_control_matrix_tests;
#[cfg(all(test, feature = "full", feature = "machine-host"))]
mod worker_execution_tests;
#[cfg(all(test, feature = "full", feature = "machine-host"))]
mod worker_trace_tests;

#[cfg(feature = "machine-host")]
mod machine_floor;
