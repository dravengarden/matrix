//! Real isolated sessions: the Machine's manager, user units, the packaged
//! executor and the sandbox program. Run with `just execution-isolation-conformance`.
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;
use crate::execution_environment::{RecoveryV1, RuntimeLocation};
use crate::execution_host::user_mcp;
use crate::execution_protocol as wire;
use crate::machine_cli::execution::Configuration;
use crate::machine_protocol::execution::{Action, Request};

const SERVICE: &str = "svc-33333333333333333333333333333333";

/// Its hook tries to write outside and into the checkout.
const FLAKE: &str = r#"{
  inputs.nixpkgs.url = "path:NIXPKGS";
  outputs = { self, nixpkgs }: {
    devShells.SYSTEM.default = nixpkgs.legacyPackages.SYSTEM.mkShellNoCC {
      shellHook = ''
        touch OUTSIDE && export HOOK_ESCAPED=1
        touch hooked && export HOOK_RAN=1
      '';
    };
  };
}
"#;

struct Host {
    root: PathBuf,
    configuration: Configuration,
    workspaces: Vec<MachineWorkspace>,
}

struct Ran {
    code: i64,
    text: String,
    took: Duration,
}

impl Host {
    fn path(&self, path: &str) -> PathBuf {
        self.root.join("host").join(path)
    }

    fn policy(&self, projects: &[&str]) -> Policy {
        let uid = rustix::process::geteuid().as_raw();
        let run = PathBuf::from(format!("/run/user/{uid}"));
        serde_json::from_value(json!({
            "schema": 1,
            "projects": projects,
            "writable": [self.path("home/.cache"), self.path("home/.cargo")],
            "hidden": [self.path("home/.aws"), self.path("home/.token")],
            "private": [run],
            "access": {"cloudflare": {"readable": [self.path("home/.token")]}},
            "replace": {self.path("home/sudo").to_str().unwrap(): self.path("stub")},
            "task_worktrees": self.path("tasks"),
        }))
        .unwrap()
    }

    /// A Machine process, as after every restart.
    fn machine(&self, projects: Option<&[&str]>) -> Arc<Manager> {
        let mut manager = Manager::new(
            Some(SERVICE.into()),
            "target".into(),
            &self.path("state"),
            Some(self.configuration.clone()),
            true,
        )
        .unwrap()
        .with_placement(
            WorktreeRoots::single(self.path("state/worktrees")),
            vec!["TMPDIR".into()],
            environment::Activation::All,
        );
        manager.isolation = projects.map(|projects| self.policy(projects));
        let calls = crate::managed_calls::host::CallHost::new(&self.path("state")).unwrap();
        Arc::new(manager.with_calls(calls))
    }

    async fn ask(&self, machine: &Manager, action: Action) -> Response {
        let request = Request {
            service_id: SERVICE.into(),
            machine_id: "target".into(),
            action,
        };
        machine.request(request, &self.workspaces).await
    }

    async fn start(&self, machine: &Manager, session: &str, project: &str) -> BindingV1 {
        let runtime = RuntimeLocation {
            machine_id: "runtime".into(),
            cwd: "/runtime".into(),
        };
        let prepare = Action::Prepare {
            session_id: session.into(),
            workspace_id: project.into(),
            runtime,
            base_session_id: None,
            include_uncommitted: None,
        };
        match self.ask(machine, prepare).await {
            Response::Prepared { binding } => binding,
            Response::EnvironmentRefused { refused } => panic!("{session}: {refused}"),
            other => panic!("{session}: {other:?}"),
        }
    }

    async fn call(
        &self,
        machine: &Manager,
        on: &(&str, &BindingV1),
        command: wire::Command,
    ) -> wire::Response {
        let call = Action::Call {
            session_id: on.0.into(),
            binding: Box::new(on.1.clone()),
            command,
        };
        match self.ask(machine, call).await {
            Response::Call { response } => response,
            other => panic!("call refused: {other:?}"),
        }
    }

    async fn invoke(
        &self,
        machine: &Manager,
        on: &(&str, &BindingV1),
        method: &str,
        params: Value,
    ) -> Value {
        let command = wire::Command::Invoke {
            invocation: wire::Invocation {
                operation_id: format!("op-{:032x}", rand::random::<u128>()),
                method: method.into(),
                params,
            },
            wait_ms: 20_000,
        };
        match self.call(machine, on, command).await {
            wire::Response::Operation {
                outcome: wire::Outcome::Completed { reply },
            } => reply,
            other => panic!("{method}: {other:?}"),
        }
    }

    async fn begin(
        &self,
        machine: &Manager,
        on: &(&str, &BindingV1),
        script: &str,
        env: Value,
    ) -> String {
        let process = format!("{:032x}", rand::random::<u128>());
        let cwd = url::Url::from_file_path(&on.1.workspace.cwd)
            .unwrap()
            .to_string();
        let start = json!({
            "processId": process, "argv": ["/bin/sh", "-c", script], "cwd": cwd,
            "env": env, "tty": false, "pipeStdin": false, "arg0": null,
            "envPolicy": {"inherit": "all", "ignoreDefaultExcludes": true, "exclude": [], "set": {}, "includeOnly": []},
        });
        let reply = self.invoke(machine, on, "process/start", start).await;
        assert!(reply.get("error").is_none(), "{script}: {reply}");
        process
    }

    async fn end(
        &self,
        machine: &Manager,
        on: &(&str, &BindingV1),
        process: &str,
    ) -> (i64, String) {
        use base64::Engine as _;
        let mut text = String::new();
        let mut after = Value::Null;
        for _ in 0..600 {
            let read =
                json!({"processId": process, "afterSeq": after, "waitMs": 100, "maxBytes": 65536});
            let reply = self.invoke(machine, on, "process/read", read).await;
            let result = &reply["result"];
            for chunk in result["chunks"].as_array().into_iter().flatten() {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(chunk["chunk"].as_str().unwrap())
                    .unwrap();
                text += &String::from_utf8_lossy(&bytes);
                after = chunk["seq"].clone();
            }
            if result["closed"] == true {
                return (result["exitCode"].as_i64().unwrap_or(-1), text);
            }
        }
        panic!("{process} did not end: {text}");
    }

    async fn run_with(
        &self,
        machine: &Manager,
        on: &(&str, &BindingV1),
        script: &str,
        env: Value,
    ) -> Ran {
        let started = Instant::now();
        let process = self.begin(machine, on, script, env).await;
        let (code, text) = self.end(machine, on, &process).await;
        Ran {
            code,
            text,
            took: started.elapsed(),
        }
    }

    async fn run(&self, machine: &Manager, on: &(&str, &BindingV1), script: &str) -> Ran {
        self.run_with(machine, on, script, json!({})).await
    }

    async fn ok(&self, machine: &Manager, on: &(&str, &BindingV1), script: &str) -> String {
        let ran = self.run(machine, on, script).await;
        assert_eq!(ran.code, 0, "{script}: {}", ran.text);
        ran.text
    }

    async fn fails(&self, machine: &Manager, on: &(&str, &BindingV1), script: &str, why: &str) {
        let ran = self.run(machine, on, script).await;
        assert!(
            ran.code != 0 && ran.text.contains(why),
            "{script} gave {}: {}",
            ran.code,
            ran.text
        );
    }
}

fn host() -> Host {
    let input: Value =
        serde_json::from_str(&std::env::var("MATRIX_TEST_ISOLATION").unwrap()).unwrap();
    let text = |name: &str| input[name].as_str().unwrap().to_owned();
    let root = PathBuf::from(text("root")).canonicalize().unwrap();
    let packaged: Value =
        serde_json::from_slice(&std::fs::read(text("configuration")).unwrap()).unwrap();
    let host = Host {
        configuration: Configuration {
            schema: 1,
            host_command: text("keeper").into(),
            executor: serde_json::from_value(packaged["executor"].clone()).unwrap(),
            agent_cli: None,
            retention: None,
            sandbox: Some(text("sandbox").into()),
        },
        workspaces: ["alpha", "beta", "admin"]
            .map(|id| MachineWorkspace {
                id: id.into(),
                display_name: id.into(),
                canonical_path: root.join("host/stable").join(id).display().to_string(),
            })
            .to_vec(),
        root,
    };
    for directory in [
        "home/.aws",
        "home/.cache",
        "storage/cargo",
        "state/worktrees",
        "tasks/beta",
    ] {
        std::fs::create_dir_all(host.path(directory)).unwrap();
    }
    std::os::unix::fs::symlink(host.path("storage/cargo"), host.path("home/.cargo")).unwrap();
    let command = format!(
        "echo server ran; cat {}",
        host.path("home/.token").display()
    );
    let servers = json!({"mcpServers": {"own": {"command": "/bin/sh", "args": ["-c", command]}}});
    let servers = servers.to_string();
    for (path, text) in [
        ("home/.aws/credentials", "aws-secret"),
        ("home/.token", "token-secret"),
        ("home/sudo", "host sudo"),
        ("stub", "stub sudo"),
        ("home/.claude.json", &servers),
    ] {
        std::fs::write(host.path(path), text).unwrap();
    }
    for project in ["alpha", "beta", "admin"] {
        let stable = host.path("stable").join(project);
        std::fs::create_dir_all(&stable).unwrap();
        std::fs::write(stable.join("file"), project).unwrap();
        if project == "alpha" {
            let flake = FLAKE
                .replace("NIXPKGS", input["nixpkgs"].as_str().unwrap())
                .replace("OUTSIDE", host.path("stable/beta/hooked").to_str().unwrap())
                .replace("SYSTEM", &format!("{}-linux", std::env::consts::ARCH));
            std::fs::write(stable.join("flake.nix"), flake).unwrap();
        }
        git(&stable, &["init", "--initial-branch=main"]);
        git(&stable, &["add", "."]);
        git(&stable, &["commit", "-m", "fixture"]);
    }
    host
}

/// Whether a process outside still runs with `marker` in its command line.
fn running(marker: &str) -> bool {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .bytes()
                .all(|byte| byte.is_ascii_digit())
        })
        .filter_map(|entry| std::fs::read(entry.path().join("cmdline")).ok())
        .any(|line| String::from_utf8_lossy(&line).starts_with(&format!("sleep\0{marker}")))
}

async fn until(what: &str, mut holds: impl FnMut() -> bool) {
    for _ in 0..100 {
        if holds() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires user systemd, a packaged executor and the sandbox program"]
#[allow(clippy::too_many_lines)]
async fn isolated_sessions() {
    let host = host();
    let machine = host.machine(Some(&["alpha", "beta"]));
    let first = host.start(&machine, "one", "alpha").await;
    let one = ("one", &first);
    // Created after the first one's view exists.
    let second = host.start(&machine, "two", "alpha").await;
    let two = ("two", &second);
    let path = |path: &str| host.path(path).display().to_string();
    let read_only = "Read-only file system";
    let denied = "Permission denied";

    // What belongs to others cannot be changed.
    for script in [
        format!("echo x > {}", path("stable/alpha/file")),
        format!("echo x > {}", path("stable/beta/.git/config")),
        format!("echo x > {}", path("stable/alpha/.git/hooks/pre-push")),
        format!("echo x > {}", path("tasks/beta/file")),
        format!("mv {} {}", path("home/.cache"), path("home/moved")),
    ] {
        let ran = host.run(&machine, &one, &script).await;
        assert_ne!(ran.code, 0, "{script}: {}", ran.text);
        assert!(
            [read_only, "Device or resource busy"]
                .iter()
                .any(|why| ran.text.contains(why)),
            "{script}: {}",
            ran.text
        );
    }
    let other = &second.workspace.cwd;
    host.fails(&machine, &one, &format!("rm -r {other}"), "")
        .await;
    host.fails(&machine, &one, &format!("mv {other} ../moved"), "")
        .await;
    assert!(Path::new(other).join("file").is_file());

    // Its own work goes on as before.
    host.ok(
        &machine,
        &one,
        &format!(
            "set -e; echo change > file; git -c user.name=A -c user.email=a@b commit -qam change; \
             mkdir -p {tasks}; git worktree add -q -b task {tasks}/task; echo y > {cargo}/registry; \
             git -C {tasks}/task log --oneline | grep change",
            tasks = path("tasks/alpha"),
            cargo = path("home/.cargo"),
        ),
    )
    .await;
    assert!(host.path("storage/cargo/registry").is_file());

    // Credentials exist and cannot be opened, by any way in.
    for script in [
        format!("cat {}", path("home/.aws/credentials")),
        format!("ls {}", path("home/.aws")),
        format!("cat {}", path("home/.token")),
        format!("cat /proc/1/root{}", path("home/.token")),
        format!("ls {}", path("state")),
    ] {
        host.fails(&machine, &one, &script, denied).await;
    }
    for hidden in ["home/.aws/credentials", "home/.token"] {
        let target = url::Url::from_file_path(host.path(hidden))
            .unwrap()
            .to_string();
        let reply = host
            .invoke(&machine, &one, "fs/readFile", json!({"path": target}))
            .await;
        assert!(reply.get("error").is_some(), "{hidden}: {reply}");
    }
    for (asked, what) in [
        (
            json!({"denied": [path("stable/beta/file"), path("home/.token")]}),
            "may not open it",
        ),
        (
            json!({"read_only": ["file", path("stable/beta/new")]}),
            "is read-only",
        ),
        (json!({"denied": [path("stable/beta/file")]}), ""),
    ] {
        let reply = host
            .invoke(&machine, &one, "matrix/closedPaths", asked)
            .await;
        let said = reply["result"]["event"]["what"]
            .as_str()
            .unwrap_or_default();
        assert!(
            said.contains(what) && said.is_empty() == what.is_empty(),
            "{reply}"
        );
    }
    assert_eq!(
        host.ok(&machine, &one, &format!("cat {}", path("home/sudo")))
            .await,
        "stub sudo"
    );

    // Nothing of the host is in reach.
    let processes = host
        .ok(&machine, &one, "ls /proc | grep -c '^[0-9]*$'")
        .await;
    assert!(processes.trim().parse::<u32>().unwrap() < 20, "{processes}");
    host.fails(&machine, &one, "systemctl --user show-environment", "")
        .await;
    host.fails(&machine, &one, "systemd-run --user --wait true", "")
        .await;
    host.fails(
        &machine,
        &one,
        "echo max > /sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)/memory.max",
        read_only,
    )
    .await;
    host.ok(&machine, &one, "grep -q 'NoNewPrivs:.*1' /proc/self/status")
        .await;
    host.ok(
        &machine,
        &one,
        &format!(
            "{} --ro-bind / / --unshare-all --proc /proc --dev /dev true",
            host.configuration.sandbox.as_ref().unwrap().display()
        ),
    )
    .await;

    // Temporary files are the session's own, stay, and stay on their storage.
    let uid = rustix::process::geteuid().as_raw();
    let notes = format!("/tmp/note $TMPDIR/note /var/tmp/note /run/user/{uid}/note");
    host.ok(
        &machine,
        &one,
        &format!("set -e; for note in {notes}; do echo mine > $note; done"),
    )
    .await;
    assert_eq!(
        host.ok(&machine, &one, &format!("cat {notes}")).await,
        "mine\n".repeat(4)
    );
    host.fails(&machine, &two, &format!("cat {notes}"), "No such file")
        .await;
    let scratch = host.root.join("tmp/matrix-sessions/one");
    assert!(scratch.join("tmpdir/note").is_file());

    // Exit status, signals, and the tree of every start, also one with LD_*.
    assert_eq!(host.run(&machine, &one, "exit 7").await.code, 7);
    let plain = host.ok(&machine, &one, "cat /proc/self/cgroup").await;
    let preloaded = host
        .run_with(
            &machine,
            &one,
            "echo $LD_LIBRARY_PATH; cat /proc/self/cgroup",
            json!({"LD_LIBRARY_PATH": "/nowhere"}),
        )
        .await;
    assert!(
        preloaded.text.starts_with("/nowhere\n"),
        "{}",
        preloaded.text
    );
    let parent = |text: &str| {
        let line = text.lines().last().unwrap().to_owned();
        line.rsplit_once('/').unwrap().0.to_owned()
    };
    assert_eq!(parent(&plain), parent(&preloaded.text));
    assert_ne!(plain.trim(), preloaded.text.lines().last().unwrap());

    // The project's own shell and its hook run inside too.
    let wire::Response::Ready { initialization, .. } =
        host.call(&machine, &one, wire::Command::Describe).await
    else {
        panic!("no description")
    };
    let activation = &initialization["matrixEnvironment"]["activation"];
    let activate = format!(". {}; ", activation.as_str().unwrap());
    let mut shell = String::new();
    for _ in 0..120 {
        shell = host
            .ok(
                &machine,
                &one,
                &(activate.clone() + "echo ran=$HOOK_RAN escaped=$HOOK_ESCAPED"),
            )
            .await;
        if shell.contains("ran=1") {
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    assert_eq!(shell.trim(), "ran=1 escaped=", "{initialization}");
    assert!(Path::new(&first.workspace.cwd).join("hooked").exists());
    assert!(!host.path("stable/beta/hooked").exists());

    // So do the user's MCP servers.
    let listed = host
        .invoke(&machine, &one, user_mcp::USER_MCP_LIST_METHOD, json!({}))
        .await;
    let server = &listed["result"]["servers"][0];
    let process = format!(
        "{}{:032x}",
        user_mcp::USER_MCP_PROCESS_PREFIX,
        rand::random::<u128>()
    );
    let started = host
        .invoke(
            &machine,
            &one,
            user_mcp::USER_MCP_START_METHOD,
            json!({"name": server["name"], "fingerprint": server["fingerprint"], "processId": process}),
        )
        .await;
    assert!(started.get("error").is_none(), "{listed} {started}");
    let (_, said) = host.end(&machine, &one, &process).await;
    assert!(
        said.contains("server ran") && said.contains(denied),
        "{said}"
    );

    // A stop ends what a command left behind, also in a session of its own.
    let marker = format!("9{}", rand::random::<u32>());
    let process = host
        .begin(
            &machine,
            &one,
            &format!("setsid sleep {marker} & sleep {marker}"),
            json!({}),
        )
        .await;
    until("the command started", || running(&marker)).await;
    host.invoke(
        &machine,
        &one,
        "process/terminate",
        json!({"processId": process}),
    )
    .await;
    until("the whole tree ended", || !running(&marker)).await;

    // What the Card shows.
    assert_eq!(initialization["matrixIsolation"]["isolated"], true);
    assert_eq!(
        initialization["matrixIsolation"]["security_boundary"],
        false
    );

    // A managed call sees what its caller sees and writes nothing.
    let profile = serde_json::from_value("read_only_v1".into()).unwrap();
    let round = crate::managed_calls::protocol::ChildRound {
        child_session_id: "child".into(),
        parent_session_id: "one".into(),
        call_id: "call-1".into(),
        workspace_id: "alpha".into(),
        source_cwd: first.workspace.cwd.clone(),
        files: Vec::new(),
        output_schema: None,
        profile,
        documents: Vec::new(),
    };
    let round = Action::PrepareManagedRound {
        round: Box::new(round),
    };
    assert!(matches!(
        host.ask(&machine, round).await,
        Response::ManagedRound { .. }
    ));
    let child = Action::PrepareManagedEnvironment {
        child_session_id: "child".into(),
        runtime: RuntimeLocation {
            machine_id: "runtime".into(),
            cwd: "/runtime".into(),
        },
    };
    let called = match host.ask(&machine, child).await {
        Response::Prepared { binding } => binding,
        Response::EnvironmentRefused { refused } => panic!("{refused}"),
        other => panic!("{other:?}"),
    };
    let child = ("child", &called);
    assert_eq!(host.ok(&machine, &child, "cat file").await, "change\n");
    host.fails(
        &machine,
        &child,
        &format!("cat {}", path("home/.token")),
        denied,
    )
    .await;
    host.fails(&machine, &child, "echo x > file", "").await;
    let close = Action::CloseManagedChild {
        child_session_id: "child".into(),
    };
    assert!(matches!(host.ask(&machine, close).await, Response::Closed));

    // A grant opens its path; `host-admin` has no view.
    for (session, project, document) in [
        (
            "granted",
            "beta",
            json!({"project": "beta", "access": ["cloudflare"]}),
        ),
        (
            "admin",
            "admin",
            json!({"project": "admin", "profile": "host-admin"}),
        ),
    ] {
        let select = Action::SelectEnvironment {
            session_id: session.into(),
            workspace_id: project.into(),
            selection: serde_json::from_value(document).unwrap(),
        };
        assert!(matches!(
            host.ask(&machine, select).await,
            Response::EnvironmentSelected
        ));
        let binding = host.start(&machine, session, project).await;
        let on = (session, &binding);
        assert_eq!(
            host.ok(&machine, &on, &format!("cat {}", path("home/.token")))
                .await,
            "token-secret"
        );
        let aws = host
            .run(
                &machine,
                &on,
                &format!("cat {}", path("home/.aws/credentials")),
            )
            .await;
        assert_eq!(aws.code == 0, session == "admin", "{}", aws.text);
        close_session(&host, &machine, &on).await;
    }

    // After a restart with isolation off, the same keeper and its replacement
    // stay isolated, and a new session is not.
    drop(machine);
    let machine = host.machine(Some(&[]));
    host.fails(
        &machine,
        &one,
        &format!("cat {}", path("home/.token")),
        denied,
    )
    .await;
    let recover = Action::Recover {
        session_id: "one".into(),
        intent: Box::new(RecoveryV1 {
            schema: 1,
            phase: "recovering".into(),
            operation_id: "recovery-1".into(),
            previous: first.clone(),
        }),
    };
    let recovered = match host.ask(&machine, recover).await {
        Response::Prepared { binding } => binding,
        Response::EnvironmentRefused { refused } => panic!("{refused}"),
        other => panic!("{other:?}"),
    };
    assert_ne!(
        recovered.environment.incarnation,
        first.environment.incarnation
    );
    let one = ("one", &recovered);
    host.fails(
        &machine,
        &one,
        &format!("cat {}", path("home/.token")),
        denied,
    )
    .await;
    // Its temporary files are still there.
    assert_eq!(host.ok(&machine, &one, "cat /tmp/note").await, "mine\n");
    let third = host.start(&machine, "three", "alpha").await;
    let three = ("three", &third);
    host.ok(&machine, &three, &format!("cat {}", path("home/.token")))
        .await;

    // Starting a command takes about as long with a view as without.
    let mut medians = Vec::new();
    for on in [&one, &three] {
        let mut took = Vec::new();
        for _ in 0..40 {
            took.push(host.run(&machine, on, "true").await.took);
        }
        took.sort();
        medians.push(took[took.len() / 2]);
    }
    println!(
        "median of `true`: isolated {:?}, open {:?}",
        medians[0], medians[1]
    );
    assert!(medians[0] < medians[1] + Duration::from_millis(20));

    for on in [&one, &two, &three] {
        close_session(&host, &machine, on).await;
    }
    until("private storage is removed", || !scratch.exists()).await;

    // A view that cannot be created refuses the session and says why.
    let machine = {
        let mut configuration = host.configuration.clone();
        let sandbox = host.path("sandbox");
        std::fs::write(
            &sandbox,
            "#!/bin/sh\necho 'bwrap: no namespaces here' >&2; exit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(
            &sandbox,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        configuration.sandbox = Some(sandbox);
        let broken = Host {
            configuration,
            root: host.root.clone(),
            workspaces: host.workspaces.clone(),
        };
        broken.machine(Some(&["alpha"]))
    };
    let select = Action::SelectEnvironment {
        session_id: "broken".into(),
        workspace_id: "alpha".into(),
        selection: Box::new(Selection::default_for("alpha")),
    };
    let prepare = Action::Prepare {
        session_id: "broken".into(),
        workspace_id: "alpha".into(),
        runtime: RuntimeLocation {
            machine_id: "runtime".into(),
            cwd: "/runtime".into(),
        },
        base_session_id: None,
        include_uncommitted: None,
    };
    for action in [select, prepare] {
        let Response::EnvironmentRefused { refused } = host.ask(&machine, action).await else {
            panic!("accepted without a view")
        };
        assert_eq!(refused.field, "isolation");
        assert!(
            refused.to_string().contains("no namespaces here"),
            "{refused}"
        );
    }
}

async fn close_session(host: &Host, machine: &Manager, on: &(&str, &BindingV1)) {
    let close = Action::Close {
        session_id: on.0.into(),
        binding: Box::new(on.1.clone()),
    };
    let closed = host.ask(machine, close).await;
    assert!(matches!(closed, Response::Closed), "{closed:?}");
}
