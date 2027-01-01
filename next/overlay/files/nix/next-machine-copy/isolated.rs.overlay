//! Startup for the separately packaged resident. The unit owns its private
//! runtime directory. Never reclaim names here, even after an unclean exit.
use super::Args;
use anyhow::{Context as _, Result, ensure};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use tokio::net::UnixListener;

fn unused(path: &Path) -> Result<()> {
    let name = path.file_name().context("missing socket name")?;
    let parent = path.parent().context("missing socket directory")?;
    ensure!(
        path.is_absolute() && parent.canonicalize()?.join(name).as_os_str() == path.as_os_str(),
        "expected canonical socket path"
    );
    for reserved in [
        "/run/user/1000/matrix/matrix-machine.sock",
        "/run/user/1000/cowboy/cowboy-machine.sock",
        "/run/matrix/provider-usage.sock",
        "/run/cowboy/provider-usage.sock",
    ] {
        ensure!(path != Path::new(reserved), "reserved socket path");
    }
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => anyhow::bail!("socket path already occupied"),
    }
}

pub(super) fn bind(args: &Args) -> Result<(UnixListener, UnixListener)> {
    ensure!(
        args.no_browser || std::env::var_os("MATRIX_MACHINE_BROWSER").is_some_and(|v| v == "1"),
        "this copy requires --no-browser or an explicit MATRIX_MACHINE_BROWSER=1"
    );
    ensure!(
        args.zed_adapter_socket.is_none(),
        "editor adapter socket unavailable"
    );
    ensure!(
        std::env::var_os("LISTEN_FDS").is_none(),
        "socket activation unavailable"
    );
    ensure!(
        args.state_dir.is_absolute() && args.state_dir.canonicalize()? == args.state_dir,
        "expected private state directory"
    );
    ensure!(args.socket != args.provider_usage_socket, "socket paths coincide");
    unused(&args.socket)?;
    unused(&args.provider_usage_socket)?;
    if let Some(files) = &args.code_adapter_socket {
        ensure!(
            files != &args.socket && files != &args.provider_usage_socket,
            "socket paths coincide"
        );
        // The supervised program binds it, and binds it again after a restart.
        unused(files)?;
    }
    // bind itself enforces exclusion if another process wins after preflight.
    let runtime = UnixListener::bind(&args.socket).context("binding runtime socket")?;
    let usage = UnixListener::bind(&args.provider_usage_socket).context("binding usage socket")?;
    std::fs::set_permissions(&args.provider_usage_socket, std::fs::Permissions::from_mode(0o660))?;
    Ok((runtime, usage))
}
