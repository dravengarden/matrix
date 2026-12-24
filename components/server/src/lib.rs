//! The Controller server on top of the shared cowboy crate.
//!
//! The base modules the server uses are re-exported at its root, so the server
//! code keeps addressing them as crate::<module> while the surface it depends
//! on stays explicit. The base crate is built with its default `full` feature.
//! A server module that starts using another base module adds it here.
#![recursion_limit = "256"]

#[cfg(unix)]
pub use cowboy::local_operator;
#[cfg(test)]
pub use cowboy::test_fifo;
pub use cowboy::{
    account_controls, acp, admin, agent_model, artifacts, auth_plugins, browser_device,
    client_auth, code_adapter, code_buffer_read, code_cache, code_review, composition, config,
    context_rollover, core, core_passkeys, core_security, deepseek_cache, diff_snapshot,
    durable_state, execution_environment, execution_protocol, file_origin, files,
    generation_retention, logs, machine_auth, machine_control, machine_convergence, machine_lanes,
    machine_protocol, machine_transport, managed_calls, managed_config, mcp_binding,
    memory_observability, observability, oidc, operation_budget, otlp, passkey, persistence,
    plugin, plugin_activation, plugin_catalog, plugin_dir, plugin_host, plugin_host_bundle,
    plugin_operation, plugin_process, plugin_runtime, plugin_runtime_args, plugin_storage,
    product_auth, project_placement, prompt_origin, provider, provider_account, provider_behavior,
    provider_catalog, provider_service, remote_runtime, review_directory, runtime, runtime_router,
    runtime_trace, runtime_wire, scheduler, send_delivery, serve_args, service_identity,
    session_context, session_folders, store, subagent_transcripts, superagent, supervisor,
    task_notifications, telemetry_binding, telemetry_file, telemetry_plugin, transcript_anchors,
    ui_logs, usage, vela, web_push, workspace, workspace_extensions,
};

pub use matrix_server_runtime::agent_api;
#[cfg(feature = "test-support")]
pub mod server;
#[cfg(not(feature = "test-support"))]
mod server;
pub use matrix_server_runtime::widgets;

#[cfg(test)]
mod cli_tests;
#[cfg(test)]
mod controller_policy_tests;
#[cfg(test)]
mod doc_translation_preference_tests;
#[cfg(test)]
mod model_audit_tests;
#[cfg(test)]
mod plugin_catalog_tests;
#[cfg(test)]
mod preference_http_tests;
#[cfg(test)]
mod session_task_stop_tests;
#[cfg(test)]
mod transcript_check_tests;

static ACTIVE_APP_STATE: std::sync::LazyLock<
    parking_lot::RwLock<Option<std::sync::Weak<server::AppState>>>,
> = std::sync::LazyLock::new(Default::default);

pub(crate) fn register_active_app_state(state: &std::sync::Arc<server::AppState>) {
    *ACTIVE_APP_STATE.write() = Some(std::sync::Arc::downgrade(state));
}

fn on_native_auth_expired(notification: cowboy::controller_hooks::NativeAuthExpiredNotification) {
    let state = ACTIVE_APP_STATE
        .read()
        .as_ref()
        .and_then(std::sync::Weak::upgrade);
    if let Some(state) = state {
        server::provider_accounts::usage::handle_native_auth_expired(&state.accounts, notification);
    }
}

/// Register the server entry points the shared CLI and supervisor call.
pub fn install_controller_hooks() {
    cowboy::controller_hooks::install(cowboy::controller_hooks::ControllerHooks {
        serve: |args| Box::pin(server::serve(args)),
        init_tracing: server::init_tracing,
        launch_extensions: server::launch_extensions,
        launch_mcp: server::launch_mcp,
        on_native_auth_expired,
    });
}
