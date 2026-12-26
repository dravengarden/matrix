//! Start the checker without a host filesystem, credentials or host network.
use matrix_codeact_runtime::supervisor::CA_BUNDLE;
use std::{path::Path, process::Command};

// Workerd loads public trust roots at startup even on a loopback-only network.
#[cfg(not(test))]
pub(super) const PUBLIC_ROOTS: &str = "/opt/matrix-views/ca-bundle.crt";
#[cfg(test)]
const PUBLIC_ROOTS: &str = CA_BUNDLE;

#[cfg(not(test))]
pub(super) const SANDBOX: &str = "/opt/matrix-views/bin/bwrap";
#[cfg(not(test))]
pub(super) const LIBRARIES: &str = "/opt/matrix-views/runtime";
#[cfg(test)]
fn test_binary(name: &str) -> std::path::PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
        .unwrap()
        .canonicalize()
        .unwrap()
}
#[cfg(test)]
const LIBRARIES: &str = "/nix/store";

pub(crate) fn launch(worker: &Path, checker: &Path, root: bool) -> Command {
    use std::os::unix::process::CommandExt;
    #[cfg(not(test))]
    let mut cmd = Command::new(SANDBOX);
    #[cfg(test)]
    let mut cmd = Command::new(test_binary("bwrap"));
    if root {
        // Drop host privileges and supplementary groups before exec. The
        // namespace also drops all capabilities and gets only loopback.
        cmd.gid(65534).uid(65534);
    }
    cmd.current_dir("/")
        .env_clear()
        .args([
            "--unshare-all",
            "--unshare-user",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
            "--cap-drop",
            "ALL",
            "--disable-userns",
            "--ro-bind",
            LIBRARIES,
            "/nix/store",
            "--ro-bind",
            PUBLIC_ROOTS,
            CA_BUNDLE,
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--ro-bind",
        ])
        .arg(worker)
        .args(["/workerd", "--ro-bind"])
        .arg(checker)
        .args(["/checker", "--chdir", "/tmp", "--", "/checker"]);
    cmd
}

#[cfg(test)]
#[test]
fn view_release_host_sandbox_cannot_read_state() -> std::io::Result<()> {
    use std::{env, fs, os::unix::fs::PermissionsExt};
    let state = env::temp_dir().join(format!("view-test-{}", std::process::id()));
    fs::create_dir(&state)?;
    fs::set_permissions(&state, fs::Permissions::from_mode(0o755))?;
    let file = state.join("state");
    fs::write(&file, "public test sentinel")?;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644))?;
    let bash = test_binary("bash");
    let probe = r#"
        test ! -r "$1/state" || exit 31
        test ! -e "$1" || exit 32
        test "$EUID" != 0 || exit 33
        test -z "${HOST_SENTINEL:-}" || exit 34
        test -r /proc/net/dev || exit 35
        while read -r iface rest; do
            case "$iface" in lo:|*[!:] ) ;; *) exit 36 ;; esac
        done < /proc/net/dev
        test -s /etc/ssl/certs/ca-certificates.crt
        test ! -w /etc/ssl/certs/ca-certificates.crt
        test ! -e /etc/passwd
        test -x /workerd
    "#;
    let result = launch(&bash, &bash, false)
        .env("HOST_SENTINEL", "test")
        .args(["-ec", probe, "probe"])
        .arg(&state)
        .status();
    fs::remove_dir_all(&state)?;
    assert_eq!(result?.code(), Some(0));
    Ok(())
}
