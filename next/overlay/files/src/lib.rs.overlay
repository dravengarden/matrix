//! Cowboy shared library.
//!
//! The public surface is intentionally tiny: binaries in this package share
//! the daemon, agent-runtime broker, worker entry points, and their versioned
//! local IPC contract. Application modules remain crate-private so the runtime
//! wire protocol — not Rust's module layout — is the compatibility boundary.

// Modules that used to be crate-private are now public so cowboy-server can use them.
#![allow(clippy::len_without_is_empty, clippy::new_without_default)]

/// The memory-first allocator the controller links (`src/main.rs`). Sibling
/// binaries such as the Machine host select it through this export: a
/// dependency of their own would change `Cargo.lock`, which retained workers
/// pin byte for byte (`retained-worker-interface-files` in `flake.nix`).
#[cfg(all(not(target_env = "msvc"), not(target_family = "wasm")))]
pub use tikv_jemallocator::Jemalloc;

#[cfg(all(test, feature = "full"))]
mod anthropic_never_leaves_floor;

#[cfg(feature = "full")]
pub use matrix_store::account_controls;
#[cfg(feature = "full")]
pub use matrix_store::actor_ledger;
#[cfg(feature = "full")]
pub use matrix_store::{file_origin, home_start};
#[cfg(feature = "full")]
pub mod acp;
#[cfg(feature = "full")]
pub mod acp_memory;
#[cfg(feature = "full")]
pub mod acp_wrap_up;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod execution_relay;
#[cfg(feature = "full")]
pub use matrix_store::admin;
#[cfg(feature = "full")]
pub use matrix_store::ledger_format;
#[cfg(all(unix, any(feature = "full", feature = "machine-host")))]
pub mod agent_mcp;
#[cfg(feature = "full")]
pub use matrix_store::agent_model;
#[cfg(feature = "full")]
pub mod agent_sink;
#[cfg(feature = "full")]
pub mod analytical_query;
#[cfg(feature = "full")]
pub use matrix_store::artifacts;
#[cfg(feature = "full")]
pub mod auth_plugins;
#[cfg(feature = "full")]
pub mod browser_device;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod cgroup;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod claude_shell;
#[cfg(feature = "full")]
pub use matrix_store::client_auth;
#[cfg(feature = "full")]
pub mod admission;
#[cfg(any(feature = "full", feature = "code-adapter"))]
pub mod code_adapter;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod code_buffer_read;
#[cfg(feature = "full")]
pub mod code_cache;
#[cfg(any(feature = "full", feature = "code-adapter"))]
pub mod code_review;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod component_proof;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod composition;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod config;
/// The configuration framework, a crate of its own that the new system shares.
/// Compiled by path for the reason given at `matrix_session_rules`.
#[cfg(any(feature = "full", feature = "machine-host"))]
#[path = "../components/config/src/lib.rs"]
pub mod matrix_config;
#[cfg(any(feature = "full", feature = "machine-host"))]
#[path = "policy_floor/mod.rs"]
pub mod matrix_policy_floor;
#[cfg(feature = "full")]
pub mod portolan;
#[cfg(feature = "full")]
pub use matrix_store::context_rollover;
#[cfg(feature = "full")]
pub mod controller_hooks;
#[cfg(feature = "full")]
pub mod core;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod cowboy_skills_catalog;
#[cfg(feature = "full")]
pub use matrix_store::core_passkeys;
#[cfg(feature = "full")]
pub use matrix_store::core_passkeys_contract;
#[cfg(feature = "full")]
pub use matrix_store::core_security;
#[cfg(feature = "full")]
pub use matrix_store::credentials;
#[cfg(any(feature = "full", feature = "machine-host"))]
#[path = "provider/deepseek_cache.rs"]
pub mod deepseek_cache;
#[cfg(any(feature = "full", feature = "machine-host"))]
#[path = "provider/deepseek_context.rs"]
pub mod deepseek_context;
#[cfg(feature = "full")]
pub mod diff_snapshot;
#[cfg(feature = "full")]
pub use matrix_store::digest;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod durable_state;
// Re-exports for code that moved to cowboy-server without a manifest edit:
// Cargo.toml and Cargo.lock are worker-generation inputs, so a new server
// dependency waits for a planned worker maintenance. Delete these and add
// `png`/`cowboy-wire` to the server manifest in that maintenance.
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_store::execution_target_environment;
#[cfg(feature = "full")]
pub use matrix_wire::agent_api as agent_api_limits;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_wire::automations;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_wire::execution_environment;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_wire::execution_protocol;
#[cfg(feature = "full")]
#[doc(hidden)]
pub use png;
#[cfg(any(feature = "full", feature = "code-adapter"))]
pub mod files;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_store::first_party_sources;
// Machine-only builds have no vault. Compile the same closed descriptor
// policy with the Machine's signature verifier.
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod generation_retention;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod legacy_provider_release;
#[cfg(all(feature = "full", unix))]
pub mod local_operator;
pub mod logs;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod machine_auth;
#[cfg(feature = "full")]
pub mod machine_control;
#[cfg(feature = "full")]
pub mod machine_convergence;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod machine_lanes;
/// Pure session decisions, a crate of its own that only the Controller calls.
/// Compiled by path because a dependency would change `Cargo.lock`, which
/// retained workers pin byte for byte (components/session-rules/README.md).
#[cfg(feature = "full")]
#[path = "../components/session-rules/src/lib.rs"]
pub mod matrix_session_rules;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod supply;
#[cfg(all(feature = "machine-host", not(feature = "full")))]
#[path = "../components/store/src/supply_descriptor/mod.rs"]
pub mod supply_descriptor;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_wire::machine_protocol;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_wire::mcp_binding;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod machine_transport;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod mcp_source_policy;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod native_mcp_launch;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_store::managed_calls;
#[cfg(feature = "full")]
#[path = "provider/managed_config.rs"]
pub mod managed_config;
#[cfg(feature = "full")]
pub mod memory_observability;
#[cfg(any(feature = "full", feature = "machine-host"))]
mod metrics_egress;
#[cfg(feature = "full")]
pub use matrix_store::model;
#[cfg(feature = "full")]
pub use matrix_store::session_agent_key;
#[cfg(feature = "full")]
pub mod native_configuration;
#[cfg(feature = "full")]
pub mod observability;
#[cfg(feature = "full")]
pub mod observability_overview;
#[cfg(feature = "full")]
pub mod oidc;
#[cfg(feature = "full")]
pub mod performance_query;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_store::operation_budget;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod otlp;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod owned_json;
#[cfg(feature = "full")]
pub use matrix_store::passkey;
#[cfg(feature = "full")]
pub use matrix_store::persistence;
#[cfg(feature = "full")]
pub mod plugin;
#[cfg(feature = "full")]
pub mod plugin_activation;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_store::plugin_auth_probe;
#[cfg(feature = "full")]
pub mod plugin_catalog;
#[cfg(feature = "full")]
pub use matrix_store::plugin_dir;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_store::plugin_host;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_store::plugin_host_bundle;
#[cfg(feature = "full")]
pub use matrix_store::plugin_operation;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod plugin_process;
#[cfg(feature = "full")]
pub mod plugin_runtime;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_store::plugin_runtime_args;
#[cfg(feature = "full")]
pub use matrix_store::plugin_storage;
#[cfg(feature = "full")]
pub use matrix_store::product_auth;
#[cfg(feature = "full")]
pub mod project_placement;
#[cfg(feature = "full")]
pub use matrix_store::prompt_origin;
#[cfg(feature = "full")]
pub mod provider;
#[cfg(feature = "full")]
pub mod subagent_transcripts;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_store::provider_behavior;
#[cfg(feature = "full")]
pub use matrix_store::transcript;
#[cfg(feature = "full")]
pub use matrix_store::transcript_anchors;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_wire::provider_account;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod provider_catalog;
#[cfg(feature = "full")]
pub mod provider_info;
#[cfg(feature = "full")]
pub use matrix_store::{provider_service, supply_descriptor};
#[cfg(feature = "full")]
pub mod remote_runtime;
#[cfg(feature = "full")]
pub use matrix_store::restored_queue;
#[cfg(feature = "full")]
pub use matrix_store::review_directory;
#[cfg(feature = "full")]
pub mod runtime;
#[cfg(feature = "full")]
pub mod runtime_router;
#[cfg(feature = "full")]
pub mod runtime_telemetry;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod runtime_trace;
#[cfg(feature = "full")]
pub mod trace_evidence;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_wire::runtime_wire;
#[cfg(feature = "full")]
pub mod scheduler;
#[cfg(feature = "full")]
pub mod send_delivery;
#[cfg(feature = "full")]
pub mod serve_args;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_wire::service_identity;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_wire::wrap_up;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub use matrix_wire::{post_edit_inspect, project_environment};
#[cfg(feature = "full")]
pub mod session_context;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod session_deletion_admission;
#[cfg(feature = "full")]
pub mod sol_delegation_delivery;
#[cfg(feature = "machine-host")]
pub use matrix_store::session_workspace;
#[cfg(feature = "full")]
pub use matrix_store::store;
#[cfg(feature = "full")]
pub use matrix_store::{session_folders, session_import, session_rows};
#[cfg(feature = "full")]
pub mod supervisor;
#[cfg(feature = "full")]
pub use matrix_store::telemetry_binding;
#[cfg(feature = "full")]
pub mod telemetry_file;
#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod telemetry_plugin;
#[cfg(feature = "full")]
pub mod upgrade_overview;
#[cfg(feature = "full")]
pub mod usage;
#[cfg(feature = "full")]
pub mod worker;
#[cfg(feature = "full")]
pub mod worker_execution;
#[cfg(feature = "full")]
pub mod worker_telemetry;
#[cfg(feature = "full")]
pub mod workspace;
#[cfg(any(feature = "full", feature = "machine-host", feature = "code-adapter"))]
pub mod workspace_roots;

#[cfg(feature = "full")]
pub use matrix_store::migration_compat;
#[cfg(all(test, feature = "full"))]
pub mod migration_policy;
#[cfg(all(test, feature = "full"))]
pub mod protocol_contract;
// Controller-only: the filtered Machine and code-adapter source closures in
// flake.nix do not carry these files, so an unconditional declaration breaks
// their release builds while the full checkout still compiles.
#[cfg(feature = "full")]
pub use matrix_store::superagent;
#[cfg(feature = "full")]
pub use matrix_store::task_notifications;
#[cfg(feature = "full")]
pub mod ui_logs;
#[cfg(feature = "full")]
pub mod vela;
#[cfg(feature = "full")]
pub mod web_push;

#[cfg(any(feature = "full", feature = "machine-host"))]
pub mod workspace_extensions;

/// FIFO fixtures use the POSIX utility: rustix's *at constructors are absent
/// on macOS. Keep special-file rejection tests active on both host platforms.
#[cfg(all(
    any(test, feature = "test-support"),
    any(feature = "full", feature = "machine-host")
))]
pub use matrix_store::test_fifo;

#[cfg(all(test, feature = "full"))]
mod store_hub_tests;
