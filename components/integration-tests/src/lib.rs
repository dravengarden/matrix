//! Cross-boundary Controller + Machine integration and conformance tests.
//!
//! Kept outside `cowboy-server` so `cowboy-server`'s unit test graph compiles
//! independently of `cowboy-machine`.

#[cfg(all(test, feature = "machine-host"))]
pub use cowboy::{
    admin, auth_plugins, browser_device, client_auth, code_adapter, code_buffer_read, composition,
    core, execution_environment, execution_protocol, ledger_format, local_operator, machine_auth,
    machine_control, machine_protocol, machine_transport, observability, operation_budget, otlp,
    plugin_activation, plugin_catalog, plugin_dir, plugin_operation, plugin_storage, product_auth,
    project_placement, provider_service, runtime_wire, store, telemetry_binding, telemetry_file,
    telemetry_plugin,
};
#[cfg(all(test, feature = "machine-host"))]
pub use matrix_machine::{machine_cli, machine_plugins};

#[cfg(all(test, feature = "machine-host"))]
mod server;

// Use the same resident WebSocket extension definitions as both endpoints.
#[cfg(all(test, feature = "machine-host"))]
#[path = "../../machine/src/machine_floor/observation.rs"]
pub mod egress_observation;

// Run the same scans in isolation and in the complete test graph.
#[cfg(test)]
#[path = "../../../tools/source-scans/mod.rs"]
mod source_scans;

// Keep the migration_policy:: namespace selected by rust_source_tests.
#[cfg(test)]
#[path = "../../../tools/source-scans/migration_policy.rs"]
mod migration_policy;
