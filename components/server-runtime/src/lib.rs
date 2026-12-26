//! The Controller server on top of the shared cowboy crate.
//!
//! The base modules the server uses are re-exported at its root, so the server
//! code keeps addressing them as crate::<module> while the surface it depends
//! on stays explicit. The base crate is built with its default `full` feature.
//! A server module that starts using another base module adds it here.
#![recursion_limit = "256"]

pub mod pack_views;
#[cfg(unix)]
pub use cowboy::local_operator;
#[cfg(test)]
pub use cowboy::test_fifo;
pub use cowboy::{
    account_controls, acp, actor_ledger, admin, admission, agent_model, artifacts, auth_plugins,
    automations, browser_device, client_auth, code_adapter, code_buffer_read, code_cache,
    code_review, composition, config, context_rollover, core, core_passkeys, core_security,
    deepseek_cache, diff_snapshot, digest, durable_state, execution_environment,
    execution_protocol, file_origin, files, generation_retention, home_start, ledger_format, logs,
    machine_auth, machine_control, machine_convergence, machine_lanes, machine_protocol,
    machine_transport, managed_calls, managed_config, matrix_session_rules, mcp_binding,
    memory_observability, model, native_mcp_launch, observability, oidc, operation_budget, otlp,
    passkey, persistence, plugin, plugin_activation, plugin_catalog, plugin_dir, plugin_host,
    plugin_host_bundle, plugin_operation, plugin_process, plugin_runtime, plugin_runtime_args,
    plugin_storage, portolan, post_edit_inspect, product_auth, project_environment,
    project_placement, prompt_origin, provider, provider_account, provider_behavior,
    provider_catalog, provider_service, remote_runtime, review_directory, runtime, runtime_router,
    runtime_trace, runtime_wire, scheduler, send_delivery, serve_args, service_identity,
    session_context, session_folders, session_import, session_rows, store, subagent_transcripts,
    superagent, supervisor, supply, task_notifications, telemetry_binding, telemetry_file,
    telemetry_plugin, transcript, transcript_anchors, ui_logs, usage, vela, web_push, workspace,
    workspace_extensions, wrap_up,
};

pub mod actor_runtime;
pub mod agent_api;
pub mod deploy_activator;
pub mod home_admission;
pub mod pack_operations;
mod pack_release;
mod provider_family;
pub mod rich_packs;
pub mod server;
pub mod view_review;
pub mod widgets;

#[cfg(test)]
pub fn install_controller_hooks() {
    cowboy::controller_hooks::install(cowboy::controller_hooks::ControllerHooks {
        serve: |_| {
            Box::pin(async { anyhow::bail!("serve unavailable in server-runtime unit tests") })
        },
        init_tracing: server::init_tracing,
        launch_extensions: server::launch_extensions,
        launch_mcp: server::launch_mcp,
        on_native_auth_expired: |_| {},
    });
}
