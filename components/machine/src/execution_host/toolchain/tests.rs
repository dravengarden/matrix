use super::*;
use std::os::unix::fs::PermissionsExt as _;

/// A keeper's private directory, a flake worktree, and an evaluator that
/// prints `shell` the way `nix print-dev-env` does.
struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    fn new(evaluator: &str, shell: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        for name in ["state", "worktree", "tools", "cli"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        let fixture = Self { root };
        fixture.write("worktree/flake.nix", "{}");
        fixture.write("shell", shell);
        fixture.executable("nix", evaluator);
        fixture.executable("tools/project-tool", "echo from-project");
        fixture
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn write(&self, name: &str, content: &str) {
        std::fs::write(self.path(name), content).unwrap();
    }

    fn executable(&self, name: &str, script: &str) {
        self.write(name, &format!("#!/bin/sh\n{script}\n"));
        std::fs::set_permissions(self.path(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn start(&self) -> Arc<Toolchain> {
        let environment = BTreeMap::from([
            ("PATH".to_owned(), std::env::var("PATH").unwrap()),
            ("HOME".to_owned(), "/home/host".to_owned()),
            ("FIXTURE".to_owned(), self.root.path().display().to_string()),
        ]);
        Toolchain::start(
            &self.path("state"),
            &self.path("worktree"),
            Launch {
                environment,
                agent_cli: Some(self.path("cli").display().to_string()),
                cgroup: None,
                view: None,
                nix: self.path("nix"),
                variables: BTreeMap::from([("PROJECT_MODE".to_owned(), "it's set".to_owned())]),
            },
        )
        .unwrap()
    }

    /// An agent command as a tool layer runs it: activation, then the command.
    async fn agent(&self, toolchain: &Toolchain, set: &[(&str, &str)], command: &str) -> String {
        self.shell(
            set,
            &format!(". {}\n{command}", toolchain.activation().display()),
        )
        .await
    }

    async fn shell(&self, set: &[(&str, &str)], script: &str) -> String {
        let output = tokio::process::Command::new("sh")
            .args(["-euc", script])
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap())
            .env("HOME", "/home/host")
            .envs(set.iter().copied())
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
}

const PRINT: &str = "cat \"$FIXTURE/shell\"";
const SHELL: &str = r#"
export PATH="$FIXTURE/tools:$PATH"
export RUST_LOG=project QUOTED="it's \$HOME" name=shell buildInputs=/nix/store/x
eval 'touch "$PWD/hook-ran"; export HOOKED=yes'
"#;

#[tokio::test]
async fn project_tools_resolve_without_nix_develop() {
    let fixture = Fixture::new(PRINT, SHELL);
    let toolchain = fixture.start();
    let output = fixture
        .agent(
            &toolchain,
            &[],
            "project-tool; printf '%s|' \"$RUST_LOG\" \"$QUOTED\" \"$HOOKED\" \"${buildInputs-none}\" \"$HOME\"; echo \"$PATH\"",
        )
        .await;
    let expected = format!(
        "from-project\nproject|it's $HOME|yes|none|/home/host|{}:{}:",
        fixture.path("cli").display(),
        fixture.path("tools").display()
    );
    assert!(output.starts_with(&expected), "{output}");
    assert_eq!(
        toolchain.describe(),
        json!({"kind": "nix", "state": "active"})
    );

    // A variable the caller set wins, and activating twice changes nothing.
    let output = fixture
        .agent(
            &toolchain,
            &[("RUST_LOG", "caller")],
            &format!(
                "before=$PATH; . {}; [ \"$before\" = \"$PATH\" ]; echo \"$RUST_LOG\"",
                toolchain.activation().display()
            ),
        )
        .await;
    assert_eq!(output, "caller\n");

    // The project's own variables are set too, also without a shell.
    let mode = "printf '%s' \"$PROJECT_MODE\"";
    assert_eq!(fixture.agent(&toolchain, &[], mode).await, "it's set");
    let values = BTreeMap::from([("PROJECT_MODE".to_owned(), "it's set".to_owned())]);
    let script = publish_variables(&fixture.path("cli"), &values).unwrap();
    let script = format!(". {}; {mode}", script.display());
    assert_eq!(fixture.shell(&[], &script).await, "it's set");
    assert_eq!(
        fixture.shell(&[("PROJECT_MODE", "caller")], &script).await,
        "caller"
    );

    fixture.write("worktree/flake.nix", "{ changed = true; }");
    assert_eq!(toolchain.describe()["state"], "stale");
}

#[tokio::test]
async fn unmarked_starts_keep_the_original_environment() {
    let fixture = Fixture::new(PRINT, SHELL);
    let toolchain = fixture.start();
    let before = fixture.shell(&[], "env | sort").await;
    fixture.agent(&toolchain, &[], ":").await;
    assert_eq!(toolchain.describe()["state"], "active");
    assert_eq!(fixture.shell(&[], "env | sort").await, before);
}

#[tokio::test]
async fn nothing_touches_the_worktree_before_an_agent_command() {
    let fixture = Fixture::new(PRINT, SHELL);
    let toolchain = fixture.start();
    let shell = fixture.path("state/project-environment/shell.rc");
    for _ in 0..100 {
        if std::fs::read(&shell).is_ok_and(|content| !content.is_empty()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!fixture.path("worktree/hook-ran").exists());
    assert_eq!(toolchain.describe()["state"], "ready");
    fixture.agent(&toolchain, &[], ":").await;
    assert!(fixture.path("worktree/hook-ran").exists());
}

#[tokio::test]
async fn slow_or_failed_resolution_never_blocks_a_session() {
    let failed = Fixture::new("echo 'error: private-value' >&2; exit 1", "");
    let toolchain = failed.start();
    let output = failed.agent(&toolchain, &[], "echo host-tools").await;
    assert_eq!(output, "host-tools\n");
    let state = toolchain.describe();
    assert_eq!(state["state"], "failed");
    assert!(
        state["reason"]
            .as_str()
            .unwrap()
            .contains("does not evaluate")
    );
    assert!(!state.to_string().contains("private-value"));
    let log = failed.path("state/project-environment/failure.log");
    assert!(
        std::fs::read_to_string(log)
            .unwrap()
            .contains("private-value")
    );

    // Once a command has waited in vain, later ones start at once and pick
    // the tools up when they are ready.
    let slow = Fixture::new(
        "while [ ! -e \"$FIXTURE/ready\" ]; do sleep 0.05; done; cat \"$FIXTURE/shell\"",
        SHELL,
    );
    let toolchain = slow.start();
    slow.write("state/project-environment/waited", "");
    let started = std::time::Instant::now();
    let output = slow.agent(&toolchain, &[], "echo host-tools").await;
    assert_eq!(output, "host-tools\n");
    assert!(started.elapsed() < Duration::from_secs(5));
    std::fs::remove_file(slow.path("state/project-environment/waited")).unwrap();
    slow.write("ready", "");
    assert_eq!(
        slow.agent(&toolchain, &[], "project-tool").await,
        "from-project\n"
    );
}

#[tokio::test]
async fn reserved_and_build_internal_names_are_dropped() {
    let fixture = Fixture::new(
        PRINT,
        r#"
export PATH="$TMPDIR/bin:$FIXTURE/tools:$PATH"
export GIT_DIR=/other HOME=/project TERM=dumb TZ=UTC TMP=/x NIX_BUILD_TOP=/x
export ANTHROPIC_BASE_URL=x API_TOKEN=x NIX_SECRET_KEY=x NIX_access_token=x LD_LIBRARY_PATH=/x
export CACHE="$TMPDIR/cache" IN_NIX_SHELL=impure
export NIX_CC_WRAPPER_TARGET_HOST_x86_64_unknown_linux_gnu=1
export NIX_CC_WRAPPER_TARGET_API_TOKEN=x NIX_CC_WRAPPER_TARGET_HOST_api_token=x
"#,
    );
    let toolchain = fixture.start();
    let output = fixture
        .agent(
            &toolchain,
            &[],
            "echo \"${GIT_DIR-}${ANTHROPIC_BASE_URL-}${API_TOKEN-}${NIX_SECRET_KEY-}${NIX_access_token-}${NIX_BUILD_TOP-}${CACHE-}\" $IN_NIX_SHELL $NIX_CC_WRAPPER_TARGET_HOST_x86_64_unknown_linux_gnu $HOME",
        )
        .await;
    assert_eq!(output, " impure 1 /home/host\n");
    assert_eq!(
        toolchain.describe()["dropped"],
        json!([
            "ANTHROPIC_BASE_URL",
            "API_TOKEN",
            "CACHE",
            "GIT_DIR",
            "LD_LIBRARY_PATH",
            "NIX_CC_WRAPPER_TARGET_API_TOKEN",
            "NIX_CC_WRAPPER_TARGET_HOST_api_token",
            "NIX_SECRET_KEY",
            "NIX_access_token"
        ])
    );
    let script = std::fs::read_to_string(fixture.path("state/project-environment/env.sh")).unwrap();
    assert!(!script.contains("/state/project-environment/tmp"));
}

#[tokio::test]
async fn hostile_flake_files_do_not_block_the_keeper() {
    let fixture = Fixture::new(PRINT, SHELL);
    rustix::fs::mknodat(
        rustix::fs::CWD,
        fixture.path("worktree/flake.lock"),
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        0,
    )
    .unwrap();
    std::fs::remove_file(fixture.path("worktree/flake.nix")).unwrap();
    std::os::unix::fs::symlink("/dev/zero", fixture.path("worktree/flake.nix")).unwrap();
    let toolchain = fixture.start();
    assert_ne!(toolchain.describe()["state"], "failed");
}

#[test]
fn a_project_tool_the_keeper_also_has_stays_on_path() {
    let path = |keeper: &str, shell: &str| {
        let of = |path: &str| BTreeMap::from([("PATH".to_owned(), path.to_owned())]);
        let script = exports(
            &of(shell),
            &of(keeper),
            None,
            Path::new("/scratch"),
            &mut Vec::new(),
        )
        .unwrap();
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("{script}echo \"$PATH\"")])
            .env("PATH", "/login")
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    assert_eq!(
        path("/bun:/usr", "/rust:/bun:/bun:/usr"),
        "/rust:/bun:/login"
    );
    assert_eq!(
        path("/bun:/usr", "/rust:/bun:/usr:/after"),
        "/rust:/after:/login"
    );
    assert_eq!(path("/bun:/usr", "/rust:/bun"), "/rust:/bun:/login");
    assert_eq!(path("/usr", "/usr"), "/login");
}

#[tokio::test]
async fn a_change_beyond_the_read_bound_is_stale() {
    use std::io::Write as _;
    let fixture = Fixture::new(PRINT, SHELL);
    let lock = std::fs::File::create(fixture.path("worktree/flake.lock")).unwrap();
    lock.set_len(MAX_SOURCE_BYTES + 1).unwrap();
    let before = source_digest(&fixture.path("worktree"));
    (&lock).write_all(b"").unwrap();
    assert_eq!(before, source_digest(&fixture.path("worktree")));
    lock.set_len(MAX_SOURCE_BYTES + 2).unwrap();
    assert_ne!(before, source_digest(&fixture.path("worktree")));
}

#[tokio::test]
async fn a_running_hook_is_pending() {
    let fixture = Fixture::new(
        PRINT,
        "while [ ! -e \"$FIXTURE/ready\" ]; do sleep 0.05; done",
    );
    let toolchain = fixture.start();
    while toolchain.describe()["state"] != "ready" {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let command = fixture.agent(&toolchain, &[], "echo done");
    let observed = async {
        while toolchain.describe()["state"] != "pending" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        fixture.write("ready", "");
    };
    let (output, ()) = tokio::join!(command, observed);
    assert_eq!(output, "done\n");
    assert_eq!(toolchain.describe()["state"], "active");
}

#[tokio::test]
async fn stopping_ends_an_evaluation_with_its_descendants() {
    let fixture = Fixture::new("sleep 300 & echo $! > \"$FIXTURE/pid\"; wait", SHELL);
    let toolchain = fixture.start();
    let pid = loop {
        match std::fs::read_to_string(fixture.path("pid")) {
            Ok(pid) if pid.ends_with('\n') => break pid.trim().to_owned(),
            _ => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    };
    toolchain.stop();
    for _ in 0..200 {
        // Gone, or a zombie nobody has reaped yet.
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) if !stat.contains(") Z ") => {}
            _ => return,
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the evaluation's descendant outlived it");
}
