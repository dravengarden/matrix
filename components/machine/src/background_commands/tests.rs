//! Unit and Linux containment tests for Target Machine background commands.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::storage::{
    BoundedOutput, CLAIM_RETENTION_MS, ClaimKind, ManifestV1, NamespaceStore, OUTPUT_EVICT_AGE_MS,
    SCHEMA_VERSION, sanitize_bytes,
};
use super::systemd::parse_and_validate_slice_properties;
use super::validate::{build_environment, validate_workspace_and_cwd};
use super::verify::parse_mountinfo;
use crate::machine_protocol::background_command::{TerminalReport, TerminalStatus};

#[test]
fn namespace_store_hashes_service_id_and_isolates_owners() {
    let dir = tempfile::tempdir().unwrap();
    // Raw service_id with path-traversal chars must be SHA-256 hashed, never interpolated.
    let store_a = NamespaceStore::open(dir.path(), "../svc/a", "hawk").unwrap();
    let store_b = NamespaceStore::open(dir.path(), "../svc/b", "hawk").unwrap();
    assert_ne!(store_a.root(), store_b.root());
    assert!(store_a.root().starts_with(dir.path().join("bg-commands")));
    assert!(store_a.root().join("owner.json").is_file());
}

#[test]
fn atomic_rename_noreplace_claims_prevent_start_vs_reconcile_toctou() {
    let dir = tempfile::tempdir().unwrap();
    let store = NamespaceStore::open(dir.path(), "svc-1", "hawk").unwrap();
    let now = 1_800_000_000_000i64;

    // Reconcile tombstones missing command_id.
    assert!(
        store
            .try_claim("bg-tomb1", ClaimKind::Tombstone, now)
            .unwrap()
            .is_ok()
    );
    // Late Start sees the tombstone and cannot overwrite it.
    let existing = store
        .try_claim("bg-tomb1", ClaimKind::Started, now + 10)
        .unwrap()
        .unwrap_err();
    assert_eq!(existing.kind, ClaimKind::Tombstone);

    // Conversely, Start winning first blocks Reconcile from tombstoning.
    assert!(
        store
            .try_claim("bg-live1", ClaimKind::Started, now)
            .unwrap()
            .is_ok()
    );
    let existing = store
        .try_claim("bg-live1", ClaimKind::Tombstone, now + 10)
        .unwrap()
        .unwrap_err();
    assert_eq!(existing.kind, ClaimKind::Started);

    // 7-day GC prunes old tombstones but retains unpurged started claims.
    store.gc(now + CLAIM_RETENTION_MS + 1).unwrap();
    assert!(store.read_claim("bg-tomb1").is_err());
    assert!(store.read_claim("bg-live1").is_ok());

    // After Purge, started claim is pruned once older than 7 days.
    store
        .purge("bg-live1", now + CLAIM_RETENTION_MS + 2)
        .unwrap();
    store.gc(now + 2 * CLAIM_RETENTION_MS + 10).unwrap();
    assert!(store.read_claim("bg-live1").is_err());
}

#[test]
fn gc_evicts_old_output_but_preserves_terminal_manifest_until_purge() {
    let dir = tempfile::tempdir().unwrap();
    let store = NamespaceStore::open(dir.path(), "svc-1", "hawk").unwrap();
    let finished_at = 1_800_000_000_000i64;
    let manifest = ManifestV1 {
        schema: SCHEMA_VERSION,
        command_id: "bg-done1".into(),
        session_id: "sess-1".into(),
        account_id: String::new(),
        unit_name: "cowboy-bg-bg-done1.service".into(),
        created_at_ms: finished_at - 1000,
        started_at_ms: finished_at - 900,
        deadline_ms: finished_at + 60_000,
        terminal: Some(TerminalReport {
            command_id: "bg-done1".into(),
            session_id: "sess-1".into(),
            status: TerminalStatus::Completed,
            exit_code: Some(0),
            reason: None,
            cleanup_confirmed: true,
            output_tail: "ok\n".into(),
            output_total_bytes: 3,
            output_truncated: false,
            finished_at_ms: finished_at,
        }),
        output_evicted: false,
    };
    store.write_manifest(&manifest).unwrap();
    let out_path = store.output_path("bg-done1").unwrap();
    fs::write(&out_path, b"hello output").unwrap();

    // Past 24h age: GC removes `.out` but keeps `.json` manifest until Purge.
    store.gc(finished_at + OUTPUT_EVICT_AGE_MS + 1).unwrap();
    assert!(!out_path.exists());
    let after = store.read_manifest("bg-done1").unwrap().unwrap();
    assert!(after.output_evicted);
    assert!(after.terminal.is_some());

    // Explicit Purge removes manifest.
    store
        .purge("bg-done1", finished_at + OUTPUT_EVICT_AGE_MS + 2)
        .unwrap();
    assert!(store.read_manifest("bg-done1").unwrap().is_none());
}

#[test]
fn bounded_output_keeps_head_and_tail_and_strips_nul_and_invalid_utf8() {
    let mut out = BoundedOutput::default();
    out.push(b"HEAD\0\xff\xfe");
    out.push(&vec![b'x'; 300 * 1024]);
    out.push(b"TAIL\0END");
    assert!(out.truncated());
    assert!(out.total_bytes() > 300 * 1024);
    let rendered = out.render();
    assert!(!rendered.contains('\0'));
    assert!(rendered.starts_with("HEAD"));
    assert!(rendered.contains("...[truncated"));
    assert!(rendered.ends_with("TAILEND"));
    assert_eq!(sanitize_bytes(b"a\0b\xffc"), "ab\u{FFFD}c");
}

#[test]
fn slice_property_validator_rejects_unconfigured_or_unlimited_slices() {
    // Missing FragmentPath (systemd auto-created unlimited slice) -> fail closed.
    assert!(
        parse_and_validate_slice_properties(
            "FragmentPath=\nMemoryMax=21474836480\nMemorySwapMax=2147483648\nTasksMax=4096\n"
        )
        .is_err()
    );
    // Infinite MemoryMax -> fail closed.
    assert!(
        parse_and_validate_slice_properties(
            "FragmentPath=/etc/systemd/user/cowboy-background.slice\nMemoryMax=infinity\nMemorySwapMax=2147483648\nTasksMax=4096\n"
        )
        .is_err()
    );
    // Valid configured slice with finite limits -> ok.
    assert!(
        parse_and_validate_slice_properties(
            "FragmentPath=/etc/systemd/user/cowboy-background.slice\nMemoryMax=21474836480\nMemorySwapMax=2147483648\nTasksMax=4096\n"
        )
        .is_ok()
    );
}

#[test]
fn workspace_and_cwd_validation_rejects_traversal_and_worktree_container() {
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("state");
    let wt_root = state_dir.join("worktrees");
    let sess_wt = wt_root.join("sess-1");
    let sub = sess_wt.join("subdir");
    let outside = dir.path().join("outside");
    let private_exec = state_dir.join("execution").join("abc");
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&private_exec).unwrap();

    // Local session leaf worktree is accepted.
    let ok = validate_workspace_and_cwd(
        &state_dir,
        None,
        &[],
        std::slice::from_ref(&wt_root),
        sess_wt.to_str().unwrap(),
        None,
        Some("subdir"),
    )
    .unwrap();
    assert_eq!(ok.cwd, fs::canonicalize(&sub).unwrap());

    // Container `state_dir/worktrees` itself is refused.
    assert!(
        validate_workspace_and_cwd(
            &state_dir,
            None,
            &[],
            std::slice::from_ref(&wt_root),
            wt_root.to_str().unwrap(),
            None,
            None,
        )
        .is_err()
    );

    // Private `state_dir/execution/abc` is refused.
    assert!(
        validate_workspace_and_cwd(
            &state_dir,
            None,
            std::slice::from_ref(&state_dir),
            &[],
            private_exec.to_str().unwrap(),
            None,
            None,
        )
        .is_err()
    );

    // `cwd` traversal outside workspace_root is refused.
    assert!(
        validate_workspace_and_cwd(
            &state_dir,
            Some((sess_wt.clone(), None)),
            &[],
            &[],
            sess_wt.to_str().unwrap(),
            None,
            Some(outside.to_str().unwrap()),
        )
        .is_err()
    );

    // Bound session workspace mismatch is refused.
    assert!(
        validate_workspace_and_cwd(
            &state_dir,
            Some((sess_wt, None)),
            std::slice::from_ref(&outside),
            &[],
            outside.to_str().unwrap(),
            None,
            None,
        )
        .is_err()
    );
}

#[test]
fn environment_builder_enforces_positive_allowlist_and_strips_xdg_runtime_dir() {
    let mut storage_env = BTreeMap::new();
    storage_env.insert("CARGO_HOME".into(), "/srv/storage/cargo".into());
    storage_env.insert("COWBOY_CALL_CONTEXT".into(), "/secret".into());
    storage_env.insert("XDG_RUNTIME_DIR".into(), "/run/user/1000".into());
    storage_env.insert("BASH_ENV".into(), "/evil.sh".into());
    storage_env.insert("LD_PRELOAD".into(), "/evil.so".into());
    storage_env.insert(
        "DBUS_SESSION_BUS_ADDRESS".into(),
        "unix:path=/run/user/1000/bus".into(),
    );
    let env = build_environment(&[], storage_env).unwrap();
    assert_eq!(env.get("TMPDIR").map(String::as_str), Some("/tmp"));
    assert!(!env.contains_key("XDG_RUNTIME_DIR"));
    assert!(!env.contains_key("COWBOY_CALL_CONTEXT"));
    assert!(!env.contains_key("BASH_ENV"));
    assert!(!env.contains_key("LD_PRELOAD"));
    assert!(!env.contains_key("DBUS_SESSION_BUS_ADDRESS"));
}

#[test]
fn mountinfo_parser_handles_escaped_spaces_and_ro_options() {
    let sample = "42 1 0:42 / /sys/fs/cgroup ro,nosuid,nodev,noexec - tmpfs tmpfs ro,size=4k,mode=555\n\
                  43 1 8:1 /work /mnt/my\\040work rw,relatime - ext4 /dev/sda1 rw\n";
    let entries = parse_mountinfo(sample);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].mount_point, "/sys/fs/cgroup");
    assert!(entries[0].is_read_only());
    assert_eq!(entries[0].fstype, "tmpfs");
    assert_eq!(entries[1].mount_point, "/mnt/my work");
    assert!(!entries[1].is_read_only());
}

#[test]
fn unit_name_uses_namespace_scoped_cowboy_bg_prefix() {
    assert_eq!(
        super::systemd::unit_name("a1b2c3d4", "bg-abc123"),
        "cowboy-bg-a1b2c3d4-bg-abc123.service"
    );
    assert_eq!(
        super::systemd::probe_unit_name("a1b2c3d4", "123"),
        "cowboy-bg-a1b2c3d4-probe-123.service"
    );
    assert_eq!(
        Path::new("/tmp/cowboy-gate-slots"),
        PathBuf::from("/tmp/cowboy-gate-slots")
    );
}

#[test]
fn state_mask_resolves_before_private_tmp_hides_the_cli_alias() {
    use super::init::StateMask;
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir_in("/var/tmp").unwrap();
    let state = root.path().join("cowboy-machine");
    fs::create_dir(&state).unwrap();
    let tmp = tempfile::tempdir_in("/tmp").unwrap();
    let alias = tmp.path().join("matrix-machine");
    symlink(&state, &alias).unwrap();
    let mask = StateMask::resolve(&alias, Path::new("/tmp"), None)
        .unwrap()
        .expect("an alias inside /tmp does not hide state outside /tmp");
    assert_eq!(mask.state_dir, state.canonicalize().unwrap());
    assert!(mask.passthroughs.is_empty());

    let tmp_state = tmp.path().join("state");
    fs::create_dir(&tmp_state).unwrap();
    let outside_alias = root.path().join("tmp-state");
    symlink(&tmp_state, &outside_alias).unwrap();
    assert!(
        StateMask::resolve(&outside_alias, Path::new("/tmp"), None)
            .unwrap()
            .is_none()
    );
}

#[test]
fn state_mask_rejects_unresolvable_symlink_instead_of_skipping_it() {
    use super::init::StateMask;
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let absent = root.path().join("absent");
    // Standalone containment harnesses may have an absent state leaf.
    assert!(
        StateMask::resolve(&absent, Path::new("/tmp"), None)
            .unwrap()
            .is_none()
    );
    let alias = root.path().join("matrix-machine");
    symlink(&absent, &alias).unwrap();
    assert!(StateMask::resolve(&alias, Path::new("/tmp"), None).is_err());
    assert!(StateMask::resolve(&alias.join(""), Path::new("/tmp"), None).is_err());
    assert!(StateMask::resolve(&alias.join("state"), Path::new("/tmp"), None).is_err());

    // Admission must refuse an unresolvable state directory as well.
    assert!(
        validate_workspace_and_cwd(
            &alias,
            None,
            &[root.path().to_path_buf()],
            &[],
            root.path().to_str().unwrap(),
            None,
            None,
        )
        .is_err()
    );
}

#[test]
fn an_unchanged_self_probe_failure_is_reported_once() {
    let mut reported = None;
    assert!(super::first_report(&mut reported, "no slice"));
    assert!(!super::first_report(&mut reported, "no slice"));
    assert!(super::first_report(&mut reported, "probe timed out"));
    assert!(super::first_report(&mut reported, "no slice"));
}

#[test]
fn self_probe_uses_private_tmp_and_removes_host_files_on_failed_result() {
    let root = tempfile::tempdir().unwrap();
    let cfg = super::ManagerConfig {
        state_dir: root.path().join("state"),
        service_id: "svc-probe".into(),
        machine_id: "fixture".into(),
        machine_tmpdir: root.path().to_path_buf(),
        gate_slots_dir: root.path().join("gate"),
        external_sockets: Vec::new(),
        extra_environment: Vec::new(),
        max_concurrent: 2,
        runner_binary: PathBuf::from("/bin/true"),
    };
    let probe_id = "bg-probe-fixture";
    let expected_dir = root.path().join("cowboy-bg-probe").join(probe_id);
    let result: anyhow::Result<()> = (|| {
        let (probe_dir, spec) = cfg.prepare_probe(probe_id)?;
        assert_eq!(probe_dir.path(), expected_dir);
        assert_eq!(spec.workspace_root, Path::new("/tmp"));
        assert_eq!(spec.cwd, Path::new("/tmp"));
        assert!(spec.output_path.starts_with(&expected_dir));
        assert!(spec.result_path.starts_with(&expected_dir));
        super::storage::write_atomic_json(
            &spec.result_path,
            &super::storage::RunnerResultV1 {
                schema: SCHEMA_VERSION,
                command_id: probe_id.into(),
                session_id: spec.session_id.clone(),
                status: TerminalStatus::Failed,
                exit_code: Some(1),
                reason: Some("fixture failure".into()),
                cleanup_confirmed: true,
                output_tail: String::new(),
                output_total_bytes: 0,
                output_truncated: false,
                finished_at_ms: 1_800_000_000_000,
            },
        )?;
        super::check_probe_result(&spec.result_path)?;
        Ok(())
    })();
    assert!(format!("{:#}", result.unwrap_err()).contains("fixture failure"));
    assert!(!expected_dir.exists());
}

#[test]
fn manager_slot_reservation_bounds_concurrent_starts() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = super::ManagerConfig {
        state_dir: dir.path().to_path_buf(),
        service_id: "svc-slot".into(),
        machine_id: "hawk".into(),
        machine_tmpdir: dir.path().join("tmp"),
        gate_slots_dir: dir.path().join("gate"),
        external_sockets: Vec::new(),
        extra_environment: Vec::new(),
        max_concurrent: 2,
        runner_binary: PathBuf::from("/bin/true"),
    };
    let manager = super::Manager::new(cfg).unwrap();
    assert!(manager.try_reserve_slot("bg-1"));
    assert!(manager.try_reserve_slot("bg-2"));
    assert!(!manager.try_reserve_slot("bg-3"));
    // Duplicate reservation for an already-reserved id is idempotent.
    assert!(manager.try_reserve_slot("bg-1"));
    manager.release_reserved_slot("bg-2");
    assert!(manager.try_reserve_slot("bg-3"));
}

#[tokio::test]
async fn await_pre_exec_verification_accepts_ok_and_rejects_err_markers() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = super::ManagerConfig {
        state_dir: dir.path().to_path_buf(),
        service_id: "svc-verify".into(),
        machine_id: "hawk".into(),
        machine_tmpdir: dir.path().join("tmp"),
        gate_slots_dir: dir.path().join("gate"),
        external_sockets: Vec::new(),
        extra_environment: Vec::new(),
        max_concurrent: 2,
        runner_binary: PathBuf::from("/bin/true"),
    };
    let manager = super::Manager::new(cfg).unwrap();
    let ok_path = manager.store.verified_path("bg-ok1").unwrap();
    fs::write(&ok_path, "ok\n").unwrap();
    assert!(
        manager
            .await_pre_exec_verification("bg-ok1", "cowboy-bg-test-bg-ok1.service", &ok_path)
            .await
            .is_ok()
    );

    let err_path = manager.store.verified_path("bg-err1").unwrap();
    fs::write(&err_path, "err:mount check failed\n").unwrap();
    let err = manager
        .await_pre_exec_verification("bg-err1", "cowboy-bg-test-bg-err1.service", &err_path)
        .await
        .unwrap_err();
    assert_eq!(err.0, "containment_verification_failed");
    assert!(err.1.contains("mount check failed"));

    // A runner result written without an `"ok"` verified marker (e.g., cgroup or
    // userns/mount setup error before pre-exec verification) must fail closed.
    let no_marker_path = manager.store.verified_path("bg-preexec1").unwrap();
    let res_path = manager.store.result_path("bg-preexec1").unwrap();
    let pre_exec_res = super::storage::RunnerResultV1 {
        schema: SCHEMA_VERSION,
        command_id: "bg-preexec1".into(),
        session_id: "sess-1".into(),
        status: TerminalStatus::Failed,
        exit_code: None,
        reason: Some("reading ready byte from PID-1 init".into()),
        cleanup_confirmed: true,
        output_tail: String::new(),
        output_total_bytes: 0,
        output_truncated: false,
        finished_at_ms: 1_800_000_000_000,
    };
    super::storage::write_atomic_json(&res_path, &pre_exec_res).unwrap();
    let pre_exec_err = manager
        .await_pre_exec_verification(
            "bg-preexec1",
            "cowboy-bg-test-bg-preexec1.service",
            &no_marker_path,
        )
        .await
        .unwrap_err();
    assert_eq!(pre_exec_err.0, "containment_verification_failed");
    assert!(pre_exec_err.1.contains("PID-1 init"));
}
