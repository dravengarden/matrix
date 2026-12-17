//! Live Linux containment integration tests exercising the real
//! `cowboy-machine __bg-runner` -> `__bg-init` PID-1 supervisor on Hawk.

#![cfg(all(target_os = "linux", feature = "machine-host"))]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use cowboy_machine::background_commands::runner::{BG_RUNNER_SUBCOMMAND, RUNNER_PROTOCOL_VERSION};
use cowboy_machine::background_commands::storage::{
    RunnerResultV1, RunnerSpecV1, SCHEMA_VERSION, write_atomic_json,
};
use cowboy_machine::background_commands::validate::{build_environment, resolve_shell};
use cowboy_machine::machine_protocol::background_command::TerminalStatus;

fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn cowboy_machine_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_cowboy-machine"))
}

fn run_bg_spec(spec: &RunnerSpecV1, spec_path: &PathBuf) -> RunnerResultV1 {
    write_atomic_json(spec_path, spec).unwrap();
    let output = Command::new(cowboy_machine_bin())
        .args([
            BG_RUNNER_SUBCOMMAND,
            "--protocol",
            &RUNNER_PROTOCOL_VERSION.to_string(),
            "--spec",
        ])
        .arg(spec_path)
        .output()
        .expect("spawn cowboy-machine __bg-runner");
    assert!(
        spec.result_path.exists(),
        "runner did not write result file; status={:?} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = fs::read(&spec.result_path).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn background_commands_containment_masks_proc_tmp_state_dir_and_shares_gate_slots() {
    // Place fixture under `$HOME/.cache` (outside `/tmp`) so `state_dir` is
    // masked by an explicit read-only tmpfs (matching real Hawk layout) rather
    // than falling under `/tmp`.
    let base_parent = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/tmp"))
        .join(".cache");
    fs::create_dir_all(&base_parent).unwrap();
    let root = tempfile::tempdir_in(&base_parent).unwrap();

    let state_dir = root.path().join("state");
    let wt_dir = state_dir.join("worktrees").join("sess-own");
    let sibling_wt = state_dir.join("worktrees").join("sess-sibling");
    fs::create_dir_all(&wt_dir).unwrap();
    fs::create_dir_all(&sibling_wt).unwrap();
    fs::write(state_dir.join("identity_ed25519"), b"TOP_SECRET_KEY").unwrap();
    fs::write(wt_dir.join("allowed.txt"), b"OWN_WORKTREE_OK").unwrap();
    fs::write(sibling_wt.join("secret.txt"), b"SIBLING_SECRET").unwrap();

    // Fake host `/tmp` control socket marker outside private `/tmp`.
    let host_tmp_secret = PathBuf::from(format!(
        "/tmp/cw-code-test-mask-{}",
        uuid::Uuid::new_v4().simple()
    ));
    fs::write(&host_tmp_secret, b"HOST_TMP_SECRET").unwrap();

    // Host shared gate-slots marker file.
    let gate_slots = PathBuf::from("/tmp/cowboy-gate-slots");
    fs::create_dir_all(&gate_slots).unwrap();
    let gate_marker_name = format!("bg-test-slot-{}.lock", uuid::Uuid::new_v4().simple());
    let gate_marker = gate_slots.join(&gate_marker_name);
    fs::write(&gate_marker, b"GATE_SLOT_SHARED").unwrap();

    let runner_dir = root.path().join("runner");
    fs::create_dir_all(&runner_dir).unwrap();
    let out_path = runner_dir.join("out.txt");
    let res_path = runner_dir.join("res.json");
    let spec_path = runner_dir.join("spec.json");

    let host_pid = std::process::id();
    let uid = rustix::process::getuid().as_raw();
    let script = format!(
        r#"set -e
# 1. Fresh /proc: host PID is invisible; shell runs as PID 2 under minimal PID-1 init.
test ! -e "/proc/{host_pid}"
test "$$" -eq 2
# 2. /sys/fs/cgroup and /run/user/<uid> are masked empty & read-only.
test -z "$(ls -A /sys/fs/cgroup)"
if [ -d "/run/user/{uid}" ]; then test -z "$(ls -A /run/user/{uid})"; fi
# 3. Host /tmp marker is hidden; TMPDIR=/tmp; XDG_RUNTIME_DIR is unset.
test ! -e "{host_tmp}"
test "$TMPDIR" = "/tmp"
test -z "${{XDG_RUNTIME_DIR:-}}"
# 4. Shared /tmp/cowboy-gate-slots is mounted rw and sees host marker.
grep -q "GATE_SLOT_SHARED" "/tmp/cowboy-gate-slots/{gate_marker_name}"
# 5. state_dir/identity_ed25519 and sibling worktree are hidden; own worktree is readable.
test ! -e "{state}/identity_ed25519"
test ! -e "{sibling}/secret.txt"
grep -q "OWN_WORKTREE_OK" "{own}/allowed.txt"
# 6. NoNewPrivs=1.
grep -q "NoNewPrivs:[[:space:]]*1" /proc/self/status
# 7. No supervisor diagnostic descriptor survives exec into the task.
for fd in /proc/$$/fd/*; do
  case "${{fd##*/}}" in
    0|1|2) ;;
    *) test ! -p "$fd" || {{ echo "unexpected inherited pipe"; exit 1; }} ;;
  esac
done
echo "ALL_CONTAINMENT_CHECKS_PASSED"
"#,
        host_pid = host_pid,
        uid = uid,
        host_tmp = host_tmp_secret.display(),
        gate_marker_name = gate_marker_name,
        state = state_dir.display(),
        sibling = sibling_wt.display(),
        own = wt_dir.display(),
    );

    let spec = RunnerSpecV1 {
        schema: SCHEMA_VERSION,
        command_id: format!("bg-test-{}", uuid::Uuid::new_v4().simple()),
        session_id: "sess-own".into(),
        account_id: String::new(),
        workspace_root: fs::canonicalize(&wt_dir).unwrap(),
        source_path: None,
        cwd: fs::canonicalize(&wt_dir).unwrap(),
        shell: resolve_shell(),
        command: script,
        environment: build_environment(&[], BTreeMap::new()).unwrap(),
        deadline_ms: unix_ms() + 15_000,
        state_dir: fs::canonicalize(&state_dir).unwrap(),
        machine_tmpdir: runner_dir.clone(),
        gate_slots_dir: gate_slots,
        external_sockets: Vec::new(),
        output_path: out_path,
        result_path: res_path,
        test_cgroup_root: None,
        extra_ro_mounts: Vec::new(),
        argv_override: None,
        lease_file: None,
    };

    let result = run_bg_spec(&spec, &spec_path);
    let _ = fs::remove_file(&host_tmp_secret);
    let _ = fs::remove_file(&gate_marker);

    assert_eq!(
        result.status,
        TerminalStatus::Completed,
        "containment script failed: reason={:?} tail={}",
        result.reason,
        result.output_tail
    );
    assert_eq!(result.exit_code, Some(0));
    assert!(result.cleanup_confirmed);
    assert!(result.output_tail.contains("ALL_CONTAINMENT_CHECKS_PASSED"));
}

#[test]
fn background_commands_containment_enforces_hard_ttl_and_exact_exit_code() {
    let base_parent = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/tmp"))
        .join(".cache");
    fs::create_dir_all(&base_parent).unwrap();
    let root = tempfile::tempdir_in(&base_parent).unwrap();
    let work = root.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let gate_slots = PathBuf::from("/tmp/cowboy-gate-slots");
    fs::create_dir_all(&gate_slots).unwrap();

    // 1. Exact non-zero exit code preserved through PID-1 status pipe.
    let spec_exit = RunnerSpecV1 {
        schema: SCHEMA_VERSION,
        command_id: format!("bg-exit-{}", uuid::Uuid::new_v4().simple()),
        session_id: "sess-exit".into(),
        account_id: String::new(),
        workspace_root: fs::canonicalize(&work).unwrap(),
        source_path: None,
        cwd: fs::canonicalize(&work).unwrap(),
        shell: resolve_shell(),
        command: "echo failing; exit 42".into(),
        environment: build_environment(&[], BTreeMap::new()).unwrap(),
        deadline_ms: unix_ms() + 15_000,
        state_dir: root.path().join("state"),
        machine_tmpdir: root.path().to_path_buf(),
        gate_slots_dir: gate_slots.clone(),
        external_sockets: Vec::new(),
        output_path: root.path().join("exit.out"),
        result_path: root.path().join("exit.res.json"),
        test_cgroup_root: None,
        extra_ro_mounts: Vec::new(),
        argv_override: None,
        lease_file: None,
    };
    let res_exit = run_bg_spec(&spec_exit, &root.path().join("exit.spec.json"));
    assert_eq!(res_exit.status, TerminalStatus::Failed);
    assert_eq!(res_exit.exit_code, Some(42));
    assert!(res_exit.output_tail.contains("failing"));

    // 2. Hard TTL expiry kills a stubborn subshell + backgrounded grandchild cleanly.
    let spec_ttl = RunnerSpecV1 {
        schema: SCHEMA_VERSION,
        command_id: format!("bg-ttl-{}", uuid::Uuid::new_v4().simple()),
        session_id: "sess-ttl".into(),
        account_id: String::new(),
        workspace_root: fs::canonicalize(&work).unwrap(),
        source_path: None,
        cwd: fs::canonicalize(&work).unwrap(),
        shell: resolve_shell(),
        command: "trap '' TERM; sleep 60 & wait".into(),
        environment: build_environment(&[], BTreeMap::new()).unwrap(),
        deadline_ms: unix_ms() + 1_200,
        state_dir: root.path().join("state"),
        machine_tmpdir: root.path().to_path_buf(),
        gate_slots_dir: gate_slots,
        external_sockets: Vec::new(),
        output_path: root.path().join("ttl.out"),
        result_path: root.path().join("ttl.res.json"),
        test_cgroup_root: None,
        extra_ro_mounts: Vec::new(),
        argv_override: None,
        lease_file: None,
    };
    let res_ttl = run_bg_spec(&spec_ttl, &root.path().join("ttl.spec.json"));
    assert_eq!(
        res_ttl.status,
        TerminalStatus::Expired,
        "expected Expired, got {:?} reason={:?} tail={}",
        res_ttl.status,
        res_ttl.reason,
        res_ttl.output_tail
    );
    assert!(res_ttl.cleanup_confirmed);
}

#[test]
fn background_commands_containment_masks_external_sockets_and_reaps_descendants() {
    let base_parent = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/tmp"))
        .join(".cache");
    fs::create_dir_all(&base_parent).unwrap();
    let root = tempfile::tempdir_in(&base_parent).unwrap();
    let work = root.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let gate_slots = PathBuf::from("/tmp/cowboy-gate-slots");
    fs::create_dir_all(&gate_slots).unwrap();

    // Fake external socket path outside `/tmp`, `/run/user`, and `state_dir`.
    let fake_sock = root.path().join("external-machine.sock");
    fs::write(&fake_sock, b"SOCKET_SECRET").unwrap();

    // Spawn a backgrounded grandchild (`sleep 60 &`) and verify:
    // 1. External socket is masked by `/dev/null` (reads empty, not SOCKET_SECRET).
    // 2. Shell exiting immediately tears down the entire PID namespace (grandchild
    //    cannot keep the job alive or leak past cleanup).
    let script = format!(
        r#"set -e
test -z "$(cat '{sock}')"
sleep 60 </dev/null >/dev/null 2>&1 &
echo "SHELL_EXITING_CLEANLY"
"#,
        sock = fake_sock.display()
    );
    let spec = RunnerSpecV1 {
        schema: SCHEMA_VERSION,
        command_id: format!("bg-ext-{}", uuid::Uuid::new_v4().simple()),
        session_id: "sess-ext".into(),
        account_id: String::new(),
        workspace_root: fs::canonicalize(&work).unwrap(),
        source_path: None,
        cwd: fs::canonicalize(&work).unwrap(),
        shell: resolve_shell(),
        command: script,
        environment: build_environment(&[], BTreeMap::new()).unwrap(),
        deadline_ms: unix_ms() + 10_000,
        state_dir: root.path().join("state"),
        machine_tmpdir: root.path().to_path_buf(),
        gate_slots_dir: gate_slots,
        external_sockets: vec![fake_sock.clone()],
        output_path: root.path().join("ext.out"),
        result_path: root.path().join("ext.res.json"),
        test_cgroup_root: None,
        extra_ro_mounts: Vec::new(),
        argv_override: None,
        lease_file: None,
    };

    let started = std::time::Instant::now();
    let res = run_bg_spec(&spec, &root.path().join("ext.spec.json"));
    assert_eq!(
        res.status,
        TerminalStatus::Completed,
        "reason={:?} tail={}",
        res.reason,
        res.output_tail
    );
    assert_eq!(res.exit_code, Some(0));
    assert!(res.cleanup_confirmed);
    assert!(res.output_tail.contains("SHELL_EXITING_CLEANLY"));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "grandchild sleep should have been torn down with PID namespace"
    );
}

#[test]
fn standalone_runner_result_failure_reaches_machine_log_store() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let state_dir = root.join("state");
    fs::create_dir(&state_dir).unwrap();
    let logs = state_dir.join("logs");
    let store = cowboy_machine::logs::storage::SqliteStore::open(logs.clone(), true).unwrap();
    let gate = root.join("not-a-directory");
    fs::write(&gate, b"fixture").unwrap();
    let spec = RunnerSpecV1 {
        schema: SCHEMA_VERSION,
        command_id: "bg-evidence-fixture".into(),
        session_id: "fixture".into(),
        account_id: String::new(),
        workspace_root: root.to_path_buf(),
        source_path: None,
        cwd: root.to_path_buf(),
        shell: resolve_shell(),
        command: "false".into(),
        environment: BTreeMap::new(),
        deadline_ms: unix_ms() + 5000,
        state_dir,
        machine_tmpdir: root.to_path_buf(),
        gate_slots_dir: gate,
        external_sockets: vec![],
        output_path: root.join("out"),
        result_path: root.join("missing-parent/result.json"),
        test_cgroup_root: None,
        extra_ro_mounts: vec![],
        argv_override: None,
        lease_file: None,
    };
    let spec_path = root.join("spec.json");
    write_atomic_json(&spec_path, &spec).unwrap();
    let output = Command::new(cowboy_machine_bin())
        .args([BG_RUNNER_SUBCOMMAND, "--protocol", "1", "--spec"])
        .arg(spec_path)
        .env_remove("MATRIX_LOGS_DIR")
        .env_remove("COWBOY_LOGS_DIR")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let query = serde_json::from_value(serde_json::json!({
        "from_ms":unix_ms()-60000,"to_ms":unix_ms()+60000,"limit":10,
        "service":"cowboy-machine","event":"cowboy.background_command.persistence_failed"
    }))
    .unwrap();
    let page = store.query(&query).unwrap();
    assert!(page.items.iter().any(|entry| {
        entry
            .attributes
            .get("cowboy.phase")
            .and_then(serde_json::Value::as_str)
            == Some("runner_result")
    }));
    assert!(page.items.iter().any(|entry| {
        entry
            .attributes
            .get("error.type")
            .and_then(serde_json::Value::as_str)
            == Some("io_NotFound")
    }));
}

/// A command or workflow of an isolated session enters the session's file view
/// from inside its own containment.
#[test]
fn background_commands_containment_enters_the_sessions_file_view() {
    use cowboy_machine::background_commands::SessionView;
    use cowboy_machine::background_commands::storage::ExtraRoMount;
    use cowboy_machine::execution_host::view::{Mount, View};

    let sandbox = std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|directory| directory.join("bwrap"))
                .find(|program| program.is_file())
        })
        .expect("the dev shell has the sandbox program");
    let base_parent = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache");
    fs::create_dir_all(&base_parent).unwrap();
    let root = tempfile::tempdir_in(&base_parent).unwrap();
    let base = root.path().canonicalize().unwrap();
    let own = base.join("state/worktrees/own");
    for directory in ["state/worktrees/own", "keys", "stable", "inputs", "runner"] {
        fs::create_dir_all(base.join(directory)).unwrap();
    }
    fs::write(base.join("keys/token"), "secret").unwrap();
    fs::write(base.join("inputs/script"), "input").unwrap();
    let runtime = PathBuf::from(format!("/run/user/{}", rustix::process::getuid().as_raw()));
    let name = |name: &str| Mount::Private { name: name.into() };
    let view = View {
        access: std::collections::BTreeSet::new(),
        write: std::collections::BTreeSet::new(),
        machine_writable: 0,
        scratch: base.join("scratch"),
        mounts: BTreeMap::from([
            (base.join("state"), Mount::Hidden),
            (own.clone(), Mount::Writable),
            (base.join("state/execution/home"), Mount::Writable),
            (base.join("keys"), Mount::Hidden),
            (PathBuf::from("/tmp"), name("tmp")),
            (PathBuf::from("/var/tmp"), name("var-tmp")),
            (runtime.join("bus"), Mount::Hidden),
            (runtime.clone(), name("run")),
        ]),
    };
    view.prepare().unwrap();
    fs::write(base.join("scratch/var-tmp/note"), "shared").unwrap();
    let view = SessionView { sandbox, view };
    let script = format!(
        r#"set -e
echo change > here; echo x > /tmp/own; echo x > "{runtime}/own"
test "$(cat /var/tmp/note)" = shared
test "$(cat /tmp/cowboy-wf/inputs/script)" = input
! echo x > /tmp/cowboy-wf/inputs/script
! cat "{base}/keys/token" && test -d "{base}/keys"
! echo x > "{base}/stable/file"
! ls "{base}/state"
exit 5
"#,
        base = base.display(),
        runtime = runtime.display(),
    );
    let shell = resolve_shell();
    let command = vec![shell.display().to_string(), "-c".into(), script];
    let gate_slots = PathBuf::from("/tmp/cowboy-gate-slots");
    fs::create_dir_all(&gate_slots).unwrap();
    let spec = RunnerSpecV1 {
        schema: SCHEMA_VERSION,
        command_id: format!("bg-view-{}", uuid::Uuid::new_v4().simple()),
        session_id: "own".into(),
        account_id: String::new(),
        workspace_root: own.clone(),
        source_path: None,
        cwd: own.clone(),
        shell: view.sandbox.clone(),
        command: String::new(),
        environment: build_environment(&[], BTreeMap::new()).unwrap(),
        deadline_ms: unix_ms() + 15_000,
        state_dir: base.join("state"),
        machine_tmpdir: base.join("runner"),
        gate_slots_dir: gate_slots,
        external_sockets: Vec::new(),
        output_path: base.join("runner/out"),
        result_path: base.join("runner/result.json"),
        test_cgroup_root: None,
        extra_ro_mounts: vec![ExtraRoMount {
            host_dir: base.join("inputs"),
            target_dir: "/tmp/cowboy-wf/inputs".into(),
        }],
        argv_override: Some(view.wrap(&own, command).unwrap()),
        lease_file: None,
    };
    let result = run_bg_spec(&spec, &base.join("runner/spec.json"));
    assert_eq!(result.exit_code, Some(5), "{}", result.output_tail);
    assert!(result.cleanup_confirmed);
    assert_eq!(fs::read_to_string(own.join("here")).unwrap(), "change\n");
    assert!(base.join("scratch/run/own").is_file());
}
