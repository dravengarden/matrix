use super::{Args, MachinePluginStore, current_platform, host_resources};
use std::sync::Arc;

pub(super) fn bootstrap_generation(args: &Args) -> String {
    if args.desired_generation.is_empty() {
        env!("CARGO_PKG_VERSION").to_owned()
    } else {
        args.desired_generation.clone()
    }
}

/// Open the Plugin store, start its Code maintenance and bring up the browser
/// manager on top of it. Units of a previous Machine process are adopted or
/// stopped before any Controller can address them.
pub(super) async fn start_plugin_runtime(
    args: &Args,
    device_config: &crate::config::Handle,
) -> anyhow::Result<(
    Arc<MachinePluginStore>,
    tokio::task::JoinHandle<()>,
    Arc<crate::machine_browser::BrowserManager>,
)> {
    let state_dir = &args.state_dir;
    let providers = Arc::new(MachinePluginStore::from_state_root(
        state_dir,
        current_platform(),
        std::env::consts::ARCH.to_owned(),
    )?);
    if let Some(service_id) = args.service_id.as_deref() {
        providers.set_service_id(service_id.to_owned());
    }
    let code_maintenance = providers.configure_code_maintenance(device_config.clone())?;
    let browsers = crate::machine_browser::BrowserManager::new(
        state_dir,
        Arc::clone(&providers),
        Some(device_config.clone()),
        host_resources::memory_headroom_bytes,
    )?;
    browsers.reconcile_at_start().await;
    host_resources::log_browser_pressure(Arc::downgrade(&browsers));
    Ok((providers, code_maintenance, browsers))
}
