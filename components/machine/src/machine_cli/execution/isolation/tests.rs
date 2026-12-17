//! What a session may reach, decided from the settings and its project. The
//! conformance test beside this file enters such a view.
use super::*;
use crate::execution_environment::ManagedBindingV1;
use crate::execution_protocol::{Executor, ManagedExecution};

mod conformance;

struct Fixture {
    root: tempfile::TempDir,
    policy: Policy,
    contract: LaunchContract,
    worktrees: WorktreeRoots,
}

fn git(directory: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@invalid",
        ])
        .args(args)
        .current_dir(directory)
        .env_remove("GIT_DIR")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// Two projects, their caches and credentials, and one session of `alpha`.
fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().canonicalize().unwrap();
    for directory in [
        "home/.cache/nix",
        "home/.aws",
        "home/.config/cloudflare",
        "storage/alpha/data",
        "storage/cargo",
        "stable/alpha",
        "stable/beta",
        "state/worktrees/one",
        "state/execution/one",
        "tasks",
        "tmp",
        "elsewhere",
    ] {
        std::fs::create_dir_all(real.join(directory)).unwrap();
    }
    std::os::unix::fs::symlink(real.join("storage/cargo"), real.join("home/.cargo")).unwrap();
    git(
        &real.join("stable/alpha"),
        &["init", "--initial-branch=main"],
    );
    let policy = serde_json::from_value(serde_json::json!({
        "schema": 1,
        "projects": ["alpha"],
        "writable": [real.join("home/.cache/nix"), real.join("home/.cargo"), real.join("home/.gone")],
        "hidden": [real.join("home/.aws"), real.join("home/.config/cloudflare")],
        "access": {"cloudflare": {"readable": [real.join("home/.config/cloudflare")]}},
        "write_roots": [real.join("storage"), real.join("home"), real.join("stable")],
        "task_worktrees": real.join("tasks"),
    }))
    .unwrap();
    let mut binding = crate::execution_environment::fixture().decode().unwrap();
    binding.managed = None;
    binding.workspace.id = "alpha".into();
    binding.workspace.source_path = real.join("stable/alpha").display().to_string();
    binding.workspace.cwd = real.join("state/worktrees/one").display().to_string();
    let contract = LaunchContract {
        schema: 1,
        session_id: "one".into(),
        binding,
        executor: Executor {
            command: "/nix/store/none/bin/codex".into(),
            sha256: "ab".repeat(32),
            version: "1.0.0".into(),
        },
        agent_cli: None,
        capability: "c".repeat(64),
        environment: BTreeMap::from([
            ("TMPDIR".to_owned(), real.join("tmp").display().to_string()),
            (
                "CARGO_BUILD_BUILD_DIR".to_owned(),
                format!(
                    "{}/{{workspace-path-hash}}",
                    real.join("storage/cargo").display()
                ),
            ),
        ]),
        call_context: None,
        managed: None,
    };
    let worktrees = WorktreeRoots::single(real.join("state/worktrees"));
    Fixture {
        root,
        policy,
        contract,
        worktrees,
    }
}

impl Fixture {
    fn path(&self, path: &str) -> PathBuf {
        self.root.path().canonicalize().unwrap().join(path)
    }

    fn text(&self, path: &str) -> String {
        self.path(path).display().to_string()
    }

    /// Private storage, which is never below `/tmp`.
    fn scratch(&self, session: &str) -> PathBuf {
        let temporary = self.path("tmp");
        let storage = if temporary.starts_with("/tmp") {
            Path::new("/var/tmp").canonicalize().unwrap()
        } else {
            temporary
        };
        storage.join(SCRATCH).join(session)
    }

    fn resolve(&self, access: &[&str], write: &[&str]) -> View {
        let write = write.iter().map(|path| self.text(path)).collect();
        let access = access.iter().map(|name| (*name).to_owned()).collect();
        self.policy
            .resolve(
                &self.contract,
                &self.path("state/execution/one"),
                &self.path("state"),
                &self.worktrees,
                &access,
                &write,
            )
            .unwrap()
    }

    fn closes(&self, view: &View, path: &str) -> Option<&'static str> {
        view.closes(&self.path(path))
    }

    fn refused(&self, access: &[&str], write: &[&str]) -> Option<String> {
        let selection: Selection = serde_json::from_value(serde_json::json!({
            "project": "alpha",
            "access": access,
            "write": write,
        }))
        .unwrap();
        let workspaces: Vec<MachineWorkspace> = ["alpha", "beta"]
            .map(|id| MachineWorkspace {
                id: id.into(),
                display_name: id.into(),
                canonical_path: self.text(&format!("stable/{id}")),
            })
            .to_vec();
        self.policy
            .check(
                &selection,
                &self.path("state"),
                &self.worktrees,
                &workspaces,
            )
            .err()
            .map(|refused| refused.to_string())
    }
}

#[test]
fn a_session_writes_its_own_project_and_caches_only() {
    let fixture = fixture();
    let view = fixture.resolve(&[], &["storage/alpha"]);
    let closes = |path: &str| fixture.closes(&view, path);
    for open in [
        "state/worktrees/one/src",
        "stable/alpha/.git/objects",
        "tasks/alpha/fix",
        "home/.cache/nix/eval",
        // The link's target is what must be writable.
        "storage/cargo/registry",
        "storage/alpha/data",
        "tmp/anything",
        "state/execution/one/project-environment",
    ] {
        assert_eq!(closes(open), None, "{open}");
    }
    for read_only in [
        "stable/alpha/src",
        "stable/alpha/.git/hooks/pre-push",
        "stable/beta",
        "tasks/beta",
        "elsewhere",
    ] {
        assert_eq!(closes(read_only), Some("read_only"), "{read_only}");
    }
    for hidden in [
        "home/.aws/credentials",
        "home/.config/cloudflare/token",
        // Another session's checkout and contract, also created later.
        "state/worktrees/two",
        "state/execution/two/contract.json",
        "state/execution/one/contract.json",
    ] {
        assert_eq!(closes(hidden), Some("hidden"), "{hidden}");
    }
    assert_eq!(view.machine_writable, 2);
    // Commands beside the session replace `/tmp`, and with it what closes paths.
    let mut contract = fixture.contract.clone();
    contract.environment.insert("TMPDIR".into(), "/tmp".into());
    let mut in_tmp = self::fixture();
    in_tmp.contract = contract;
    let in_tmp = in_tmp.resolve(&[], &[]);
    assert!(in_tmp.scratch.ends_with("matrix-sessions/one") && !in_tmp.scratch.starts_with("/tmp"));
    assert_eq!(view.scratch, fixture.scratch("one"));
    assert!(fixture.path("stable/alpha/.git/hooks").is_dir());
}

#[test]
fn a_grant_opens_exactly_its_own_paths() {
    let fixture = fixture();
    let view = fixture.resolve(&["cloudflare"], &[]);
    assert_eq!(
        fixture.closes(&view, "home/.config/cloudflare/token"),
        Some("read_only")
    );
    assert_eq!(
        fixture.closes(&view, "home/.aws/credentials"),
        Some("hidden")
    );
}

#[test]
fn other_checkouts_stay_closed_in_a_writable_storage_directory() {
    let mut fixture = fixture();
    std::fs::create_dir_all(fixture.path("storage/alpha/worktrees")).unwrap();
    fixture.worktrees = WorktreeRoots::single(fixture.path("storage/alpha/worktrees"));
    let view = fixture.resolve(&[], &["storage/alpha"]);
    assert_eq!(fixture.closes(&view, "storage/alpha/data"), None);
    assert_eq!(
        fixture.closes(&view, "storage/alpha/worktrees/two"),
        Some("read_only")
    );
    for checkouts in ["storage/alpha/worktrees", "storage/alpha/worktrees/two"] {
        std::fs::create_dir_all(fixture.path(checkouts)).unwrap();
        let refused = fixture.refused(&[], &[&fixture.text(checkouts)]).unwrap();
        assert!(refused.contains("sessions' checkouts"), "{refused}");
    }
}

#[test]
fn a_link_among_the_task_worktrees_opens_nothing() {
    let fixture = fixture();
    std::fs::create_dir(fixture.path("tasks/beta")).unwrap();
    std::os::unix::fs::symlink(fixture.path("tasks/beta"), fixture.path("tasks/alpha")).unwrap();
    let view = fixture.resolve(&[], &[]);
    assert_eq!(fixture.closes(&view, "tasks/beta/fix"), Some("read_only"));
}

#[test]
fn a_managed_call_writes_nothing_and_sees_the_same_credentials() {
    let mut fixture = fixture();
    fixture.contract.binding.managed = Some(ManagedBindingV1 {
        parent_session_id: "parent".into(),
        profile: serde_json::from_value("read_only_v1".into()).unwrap(),
    });
    fixture.contract.managed = Some(ManagedExecution {
        profile: serde_json::from_value("read_only_v1".into()).unwrap(),
        round_path: fixture.text("state/execution/managed/one/round.json"),
    });
    let view = fixture.resolve(&["cloudflare"], &[]);
    let closes = |path: &str| fixture.closes(&view, path);
    assert_eq!(closes("state/worktrees/one"), Some("read_only"));
    assert_eq!(closes("stable/alpha/.git"), Some("read_only"));
    assert_eq!(closes("storage/cargo"), Some("read_only"));
    assert_eq!(closes("home/.config/cloudflare"), Some("read_only"));
    assert_eq!(closes("home/.aws"), Some("hidden"));
    assert_eq!(
        closes("state/execution/managed/one/round.json"),
        Some("read_only")
    );
}

#[test]
fn a_write_entry_must_be_the_projects_own_storage() {
    let fixture = fixture();
    let one = |path: &str| fixture.refused(&[], &[&fixture.text(path)]);
    assert_eq!(one("storage/alpha"), None);
    for (path, why) in [
        ("storage/absent", "does not exist"),
        ("home/.cargo", "contains a link"),
        ("elsewhere", "outside the storage"),
        ("home/.aws", "credentials"),
        // Its parent would hold them as well.
        ("home", "credentials"),
        ("stable/beta", "another project's checkout"),
        ("stable", "another project's checkout"),
    ] {
        let refused = one(path).unwrap();
        assert!(refused.contains(why), "{path}: {refused}");
    }
    std::fs::write(fixture.path("storage/file"), "").unwrap();
    assert!(one("storage/file").unwrap().contains("not a directory"));
    let unknown = fixture.refused(&["cloudflare", "moon"], &[]).unwrap();
    assert!(unknown.contains("access") && unknown.contains("`moon`"));
}

#[test]
fn settings_name_plain_absolute_paths() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("isolation.json");
    let read = |text: &str| {
        std::fs::write(&path, text).unwrap();
        Policy::read(&path)
    };
    let policy = read(r#"{"schema":1,"projects":["*"]}"#).unwrap();
    assert!(policy.covers("anything"));
    assert!(!read(r#"{"schema":1}"#).unwrap().covers("anything"));
    for invalid in [
        "",
        r#"{"schema":2}"#,
        r#"{"schema":1,"future":[]}"#,
        r#"{"schema":1,"hidden":["home/.aws"]}"#,
        r#"{"schema":1,"writable":["/home/../etc"]}"#,
        r#"{"schema":1,"access":{"a":{"writable":["x"]}}}"#,
        r#"{"schema":1,"replace":{"/etc/ssh":"copy"}}"#,
    ] {
        assert!(read(invalid).is_err(), "{invalid}");
    }
    assert!(Policy::read(&directory.path().join("absent")).is_err());
}

fn manager(fixture: &Fixture) -> Manager {
    Manager::new(
        Some(format!("svc-{}", "1".repeat(32))),
        "hawk".into(),
        &fixture.path("state"),
        None,
        false,
    )
    .unwrap()
    .with_placement(
        fixture.worktrees.clone(),
        Vec::new(),
        environment::Activation::All,
    )
}

/// Admit a keeper of `session` in a new directory, as a start or a recovery.
fn admit(manager: &Manager, contract: &LaunchContract, session: &str) -> Option<Option<View>> {
    let mut contract = contract.clone();
    contract.session_id = session.into();
    let directory = manager.root.join(session);
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    manager.admit_isolation(&directory, &contract).unwrap();
    directory
        .join(view::FILE)
        .exists()
        .then(|| view::read(&directory).unwrap())
}

#[test]
fn a_session_keeps_the_access_it_was_admitted_with() {
    let fixture = fixture();
    let contract = &fixture.contract;
    let mut manager = manager(&fixture);
    // No settings: exactly the files of earlier releases.
    assert_eq!(admit(&manager, contract, "old"), None);
    std::fs::create_dir_all(manager.root.join("recoveries/old")).unwrap();

    manager.isolation = Some(fixture.policy.clone());
    let first = admit(&manager, contract, "one").unwrap().unwrap();
    // A replacement of a keeper from before isolation stays as it was.
    assert_eq!(admit(&manager, contract, "old"), Some(None));
    // Turned off, the same session stays isolated and a new one is not.
    manager.isolation.as_mut().unwrap().projects.clear();
    assert_eq!(admit(&manager, contract, "one"), Some(Some(first.clone())));
    assert_eq!(admit(&manager, contract, "two"), Some(None));
    manager.isolation = None;
    assert_eq!(admit(&manager, contract, "one"), Some(Some(first)));
    // Turned on again, a session admitted without isolation stays without.
    manager.isolation = Some(fixture.policy.clone());
    assert_eq!(admit(&manager, contract, "two"), Some(None));
    // Once closed, nothing is left.
    let scratch = fixture.scratch("one");
    std::fs::create_dir_all(scratch.join("tmp")).unwrap();
    manager.forget_isolation("one");
    assert!(!scratch.exists() && admitted(&manager.root, "one").unwrap().is_none());
}

#[test]
fn a_managed_call_follows_its_caller() {
    let fixture = fixture();
    let mut manager = manager(&fixture);
    manager.isolation = Some(fixture.policy.clone());
    admit(&manager, &fixture.contract, "isolated").unwrap();
    manager.isolation.as_mut().unwrap().projects.clear();
    admit(&manager, &fixture.contract, "open").unwrap();
    manager.isolation = Some(fixture.policy.clone());
    let mut child = fixture.contract.clone();
    let mut of = |manager: &Manager, parent: &str, name: &str| {
        child.binding.managed = Some(ManagedBindingV1 {
            parent_session_id: parent.into(),
            profile: serde_json::from_value("read_only_v1".into()).unwrap(),
        });
        admit(manager, &child, name).flatten()
    };
    let view = of(&manager, "isolated", "child-a").unwrap();
    assert!(of(&manager, "open", "child-b").is_none());
    // Its caller runs on another Machine.
    assert!(of(&manager, "remote", "child-c").is_some());
    let closes = |view: &View, path: &str| view.closes(&fixture.path(path));
    assert_eq!(closes(&view, "home/.aws"), Some("hidden"));
    assert_eq!(closes(&view, "storage/cargo"), Some("read_only"));
    assert_eq!(closes(&view, "stable/alpha/.git"), Some("read_only"));
    assert_eq!(view.scratch, fixture.scratch("child-a"));
    // Also when the Machine's settings changed since or are gone.
    manager.isolation = None;
    let later = of(&manager, "isolated", "child-d").unwrap();
    assert_eq!(closes(&later, "home/.aws"), Some("hidden"));
    assert_eq!(
        closes(&later, "state/execution/isolated/project-environment"),
        Some("hidden")
    );
    assert!(of(&manager, "remote", "child-e").is_none());
}

#[tokio::test]
async fn a_machine_that_cannot_enforce_refuses_instead() {
    let fixture = fixture();
    let mut manager = manager(&fixture);
    manager.isolation = Some(fixture.policy.clone());
    let check = async |manager: &Manager, selection: Selection| {
        manager
            .check_isolation("new", &selection, &[])
            .await
            .map_err(|refused| (refused.field.clone(), refused.to_string()))
    };
    let (field, text) = check(&manager, Selection::default_for("alpha"))
        .await
        .unwrap_err();
    assert_eq!(field, "isolation");
    assert!(text.contains("no sandbox program"), "{text}");
    // Other projects and `host-admin` need nothing from it.
    check(&manager, Selection::default_for("beta"))
        .await
        .unwrap();
    let admin = Selection {
        profile: Profile::HostAdmin,
        ..Selection::default_for("alpha")
    };
    check(&manager, admin).await.unwrap();
    // Without settings a Machine knows no names.
    manager.isolation = None;
    let granted = Selection {
        access: BTreeSet::from(["cloudflare".to_owned()]),
        ..Selection::default_for("alpha")
    };
    assert_eq!(check(&manager, granted).await.unwrap_err().0, "access");
}
