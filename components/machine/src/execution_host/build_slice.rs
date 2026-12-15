//! Route native builds on the execution target, after sandbox policy and
//! before the executor starts the process. The ledger keeps the original argv.
use serde_json::Value;
use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

fn is_build_command(argv: &[&str], depth: usize) -> bool {
    if depth > 6 {
        return false;
    }
    let Some((program, args)) = argv.split_first() else {
        return false;
    };
    let name = program.rsplit('/').next().unwrap_or_default();
    let sub = args.first().copied().unwrap_or_default();
    match name {
        "cargo" | "rustc" | "vitest" => true,
        "go" => matches!(sub, "build" | "test"),
        "bun" => sub == "test",
        "just" => matches!(sub, "check-compact" | "verify") || sub.starts_with("test-"),
        "nix" => {
            sub == "build"
                || (sub == "develop" && args.iter().any(|a| a.rsplit('/').next() == Some("just")))
        }
        "env" | "exec" | "command" => is_build_command(args, depth + 1),
        "sh" | "bash" | "zsh" | "dash" => args.windows(2).any(|pair| {
            pair[0].starts_with('-') && pair[0].ends_with('c') && shell_build(pair[1], depth + 1)
        }),
        _ if program.split_once('=').is_some_and(|(key, _)| {
            !key.is_empty() && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        }) =>
        {
            is_build_command(args, depth + 1)
        }
        _ => false,
    }
}

// Split command lists outside quotes, then let shell-words decode each argv.
// Never evaluate the script or scan arbitrary arguments as commands.
fn shell_build(script: &str, depth: usize) -> bool {
    let mut quote = None;
    let mut escaped = false;
    let mut start = 0;
    for (end, ch) in script.char_indices().chain([(script.len(), '\n')]) {
        if escaped {
            escaped = false;
        } else if ch == '\\' && quote != Some('\'') {
            escaped = true;
        } else if quote == Some(ch) {
            quote = None;
        } else if quote.is_none() && matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if quote.is_none() && matches!(ch, ';' | '&' | '|' | '\n') {
            if let Ok(words) = shell_words::split(&script[start..end])
                && is_build_command(&words.iter().map(String::as_str).collect::<Vec<_>>(), depth)
            {
                return true;
            }
            start = end + 1;
        }
    }
    false
}

async fn available() -> bool {
    use tokio::process::Command;
    static AVAILABLE: tokio::sync::OnceCell<bool> = tokio::sync::OnceCell::const_new();
    *AVAILABLE
        .get_or_init(|| async {
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                let Ok(run) = Command::new("systemd-run")
                    .arg("--help")
                    .kill_on_drop(true)
                    .output()
                    .await
                else {
                    return false;
                };
                if !run.status.success()
                    || !String::from_utf8_lossy(&run.stdout).contains("--expand-environment")
                {
                    return false;
                }
                Command::new("systemctl")
                    .args([
                        "--user",
                        "show",
                        "cowboy-build.slice",
                        "-p",
                        "LoadState",
                        "-p",
                        "FragmentPath",
                    ])
                    .kill_on_drop(true)
                    .output()
                    .await
                    .is_ok_and(|out| {
                        let text = String::from_utf8_lossy(&out.stdout);
                        out.status.success()
                            && text.lines().any(|s| s == "LoadState=loaded")
                            && text.lines().any(|s| s.starts_with("FragmentPath=/"))
                    })
            })
            .await
            .unwrap_or(false)
        })
        .await
}

pub(super) async fn route(params: &mut Value, helper: &Path) {
    route_with(params, helper, available()).await;
}

async fn route_with(params: &mut Value, helper: &Path, probe: impl Future<Output = bool>) {
    let loader_override = |env: &Value| {
        env.as_object()
            .is_some_and(|vars| vars.keys().any(|name| name.starts_with("LD_")))
    };
    if !cfg!(target_os = "linux")
        || loader_override(&params["env"])
        || loader_override(&params["envPolicy"]["set"])
        || ["sandbox", "arg0", "networkProxy", "managedNetwork"]
            .iter()
            .any(|k| !params[k].is_null())
        || params["enforceManagedNetwork"] == true
    {
        return;
    }
    let Some(argv) = params["argv"]
        .as_array()
        .and_then(|a| a.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
    else {
        return;
    };
    if is_build_command(&argv, 0)
        && probe.await
        && let Some(helper) = helper.to_str()
    {
        let mut wrapped = vec![helper, "__launch-build"];
        wrapped.extend(argv);
        params["argv"] = serde_json::json!(wrapped);
    }
}

fn run_args(helper: &Path, pid: u32) -> Vec<OsString> {
    let mut args = [
        "--user",
        "--wait",
        "--pipe",
        "--collect",
        "--slice=cowboy-build.slice",
        "--quiet",
        "--same-dir",
        "--expand-environment=no",
        "--no-ask-password",
        "--",
    ]
    .map(OsString::from)
    .to_vec();
    args.extend([
        helper.into(),
        "__watch-build".into(),
        pid.to_string().into(),
    ]);
    args
}

/// The executor owns systemd-run's PID. A SIGKILL on its process tree must
/// also end the transient service, even for a build producing no more output.
pub fn dispatch(args: &[OsString]) -> std::io::Result<Option<i32>> {
    match args {
        [helper, mode, program, rest @ ..] if mode == "__launch-build" => {
            // A clean-room execution environment may lack the keeper's bus.
            if std::env::var_os("XDG_RUNTIME_DIR").is_none()
                && std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none()
            {
                return Err(Command::new(program).args(rest).exec());
            }
            // Only retry a failed exec, never replay a started build.
            let _error = Command::new("systemd-run")
                .args(run_args(Path::new(helper), std::process::id()))
                .arg(program)
                .args(rest)
                .exec();
            Err(Command::new(program).args(rest).exec())
        }
        [_, mode, owner, program, rest @ ..] if mode == "__watch-build" => {
            use std::os::unix::ffi::OsStrExt;
            use std::os::unix::process::ExitStatusExt;
            let pid = owner
                .to_string_lossy()
                .parse::<u32>()
                .map_err(std::io::Error::other)?;
            // Pin this launcher even across PID reuse. Accept only the
            // systemd-run invocation that requested this exact command.
            use std::os::fd::AsRawFd;
            let owner_dir = std::fs::File::open(format!("/proc/{pid}"))?;
            let proc = std::path::PathBuf::from(format!("/proc/self/fd/{}", owner_dir.as_raw_fd()));
            let cmdline = std::fs::read(proc.join("cmdline"))?;
            let argv = cmdline
                .strip_suffix(&[0])
                .unwrap_or(&cmdline)
                .split(|b| *b == 0)
                .collect::<Vec<_>>();
            if !argv.ends_with(&args.iter().map(|a| a.as_bytes()).collect::<Vec<_>>()) {
                return Err(std::io::Error::other("build launcher changed"));
            }
            // Preserve the executor's exact environment without passing secrets
            // in argv or inheriting the user manager's unrelated environment.
            let env = std::fs::read(proc.join("environ"))?;
            let mut cmd = Command::new(program);
            cmd.args(rest).env_clear();
            for pair in env.split(|b| *b == 0) {
                if let Some(i) = pair.iter().position(|b| *b == b'=') {
                    cmd.env(
                        std::ffi::OsStr::from_bytes(&pair[..i]),
                        std::ffi::OsStr::from_bytes(&pair[i + 1..]),
                    );
                }
            }
            let mut child = cmd.spawn()?;
            loop {
                if let Some(status) = child.try_wait()? {
                    return Ok(Some(
                        status
                            .code()
                            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
                    ));
                }
                if !proc.join("exe").exists() {
                    child.kill()?;
                    child.wait()?;
                    return Ok(Some(137));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_slice_classifies_commands_not_mentions() {
        for script in [
            "cargo check",
            "/bin/rustc foo",
            "go test ./...",
            "go build",
            "just check-compact",
            "just verify",
            "just test-rust-filter xyz",
            "nix build .",
            "nix develop -c just lint",
            "vitest",
            "bun test",
            "cd repo && env RUST_LOG=info cargo test",
            "bash -lc 'cargo test'",
        ] {
            assert!(is_build_command(&["/bin/sh", "-c", script], 0), "{script}");
        }
        for script in [
            "git status",
            "echo 'cargo test && go test'",
            "rg cargo",
            "go version",
            "bun install",
            "just --list",
            "nix develop -c git status",
            "cargo-fmt",
        ] {
            assert!(!is_build_command(&["bash", "-lc", script], 0), "{script}");
        }
    }

    #[tokio::test]
    async fn build_slice_arguments_and_sandbox_fallback() {
        let helper = Path::new("/keeper");
        let args = run_args(helper, 42);
        assert_eq!(
            args[..5],
            [
                "--user",
                "--wait",
                "--pipe",
                "--collect",
                "--slice=cowboy-build.slice"
            ]
        );
        assert_eq!(
            args[args.len() - 4..],
            ["--", "/keeper", "__watch-build", "42"]
        );
        let mut build = serde_json::json!({"argv":["bash","-lc","cargo test $FILTER"], "cwd":"file:///project"});
        let original = build.clone();
        route_with(&mut build, helper, async { false }).await;
        assert_eq!(build, original);
        route_with(&mut build, helper, async { true }).await;
        if cfg!(target_os = "linux") {
            assert_eq!(
                build["argv"],
                serde_json::json!([
                    "/keeper",
                    "__launch-build",
                    "bash",
                    "-lc",
                    "cargo test $FILTER"
                ])
            );
            assert_eq!(build["cwd"], original["cwd"]);
        } else {
            assert_eq!(build, original);
        }
        for mut params in [
            serde_json::json!({"argv":["cargo","test"],"sandbox":{}}),
            serde_json::json!({"argv":["git","status"]}),
            serde_json::json!({"argv":["cargo","build"],"env":{"LD_PRELOAD":"library"}}),
        ] {
            let original = params.clone();
            route_with(&mut params, helper, async { true }).await;
            assert_eq!(params, original);
        }
    }
}
