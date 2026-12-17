//! The argument plan without entering a view. `view_conformance` enters one.
use super::*;

fn view(root: &Path, mounts: &[(&str, Mount)]) -> View {
    View {
        access: BTreeSet::new(),
        write: BTreeSet::new(),
        machine_writable: 1,
        scratch: root.join("scratch"),
        mounts: mounts
            .iter()
            .map(|(path, mount)| (root.join(path), mount.clone()))
            .collect(),
    }
}

fn plan(view: &View) -> Vec<String> {
    view.arguments(None, Path::new("/w"))
        .into_iter()
        .map(|argument| argument.into_string().unwrap())
        .collect()
}

#[test]
fn deeper_entries_win_and_an_opened_hidden_directory_lists_nothing() {
    let root = tempfile::tempdir().unwrap();
    for directory in ["home/state/own", "home/keys", "home/cache"] {
        std::fs::create_dir_all(root.path().join(directory)).unwrap();
    }
    let view = view(
        root.path(),
        &[
            ("home/state/own", Mount::Writable),
            ("home/state", Mount::Hidden),
            ("home/keys", Mount::Hidden),
            ("home/cache", Mount::Writable),
            ("home/absent", Mount::Hidden),
            ("home/gone", Mount::Writable),
        ],
    );
    let plan = plan(&view);
    let at = |text: &str| {
        let path = root.path().join(text).display().to_string();
        plan.iter().rposition(|argument| *argument == path)
    };
    let (state, own) = (at("home/state").unwrap(), at("home/state/own").unwrap());
    let opened = plan
        .iter()
        .position(|argument| argument == "--tmpfs")
        .unwrap();
    assert!(
        opened < own && own < state,
        "made read-only after its entries"
    );
    assert_eq!(plan[state - 1], "--remount-ro");
    assert!(plan[at("home/keys").unwrap() - 1].ends_with(".closed/directory"));
    // What is not there cannot be mounted on.
    assert!(at("home/absent").is_none() && at("home/gone").is_none());
    assert_eq!(plan.last().unwrap(), "--");
}

#[test]
fn nothing_is_mounted_inside_a_closed_directory() {
    let root = tempfile::tempdir().unwrap();
    for directory in ["keys/store/inner", "state/own", "state/other"] {
        std::fs::create_dir_all(root.path().join(directory)).unwrap();
    }
    let view = view(
        root.path(),
        &[
            ("keys", Mount::Hidden),
            ("keys/store", Mount::Hidden),
            ("keys/store/inner", Mount::Hidden),
            ("state", Mount::Hidden),
            ("state/own", Mount::Writable),
            ("state/other", Mount::Hidden),
        ],
    );
    let plan = plan(&view);
    let mounted = |text: &str| plan.contains(&root.path().join(text).display().to_string());
    assert!(mounted("keys") && !mounted("keys/store") && !mounted("keys/store/inner"));
    // Beneath an opened one the entry still says that the path exists.
    assert!(mounted("state/own") && mounted("state/other"));
}

#[test]
fn private_directories_stay_on_their_storage() {
    let root = tempfile::tempdir().unwrap();
    let mut view = view(root.path(), &[]);
    for (path, name) in [("/tmp", "tmp"), ("/var/tmp", "var-tmp")] {
        view.mounts
            .insert(path.into(), Mount::Private { name: name.into() });
    }
    view.prepare().unwrap();
    view.prepare().unwrap();
    assert_eq!(
        view.private(Path::new("/tmp/a/b")),
        Some(root.path().join("scratch/tmp/a/b"))
    );
    assert_eq!(view.private(Path::new("/tmpfiles")), None);
    let uid = rustix::process::geteuid().as_raw();
    let codex = root.path().join(format!("scratch/tmp/codex-daemon-{uid}"));
    assert_eq!(std::fs::metadata(codex).unwrap().mode() & 0o777, 0o700);
    // Also a module cache's read-only directories go with the session.
    let locked = root.path().join("scratch/tmp/mod/inner");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::write(locked.join("file"), "x").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    remove_scratch(&view.scratch).unwrap();
    assert!(!view.scratch.exists());
    remove_scratch(&view.scratch).unwrap();
}

#[test]
fn a_damaged_isolation_never_means_none() {
    let state = tempfile::tempdir().unwrap();
    assert!(read(state.path()).unwrap().is_none());
    let path = state.path().join(FILE);
    let write = |text: &str, mode: u32| {
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        read(state.path())
    };
    assert!(write(r#"{"schema":1}"#, 0o600).unwrap().is_none());
    assert!(write("", 0o600).is_err());
    assert!(write(r#"{"schema":2}"#, 0o600).is_err());
    assert!(write(r#"{"schema":1,"future":true}"#, 0o600).is_err());
    assert!(write(r#"{"schema":1}"#, 0o644).is_err());
}

#[test]
fn a_description_is_bounded_and_says_what_it_left_out() {
    let root = tempfile::tempdir().unwrap();
    let mut view = view(root.path(), &[]);
    view.write = (0..16)
        .map(|index| format!("/{}/{index:02}", "x".repeat(500)))
        .collect();
    view.access = BTreeSet::from(["cloudflare".to_owned()]);
    let described = view.describe();
    assert!(described.to_string().len() < 4096);
    assert_eq!(described["write_total"], 16);
    assert_eq!(described["write"].as_array().unwrap().len(), 4);
    assert_eq!(described["access"], json!(["cloudflare"]));
    assert_eq!(described["security_boundary"], false);
    view.write.clear();
    assert!(view.describe().get("write_total").is_none());
}

#[test]
fn a_closed_path_is_named_by_its_nearest_entry() {
    let root = tempfile::tempdir().unwrap();
    let view = view(
        root.path(),
        &[
            ("home/keys", Mount::Hidden),
            ("work", Mount::Writable),
            ("work/.git/hooks", Mount::ReadOnly),
        ],
    );
    let closes = |path: &str| view.closes(&root.path().join(path));
    assert_eq!(closes("home/keys/id"), Some("hidden"));
    assert_eq!(closes("home/other"), Some("read_only"));
    assert_eq!(closes("work/a"), None);
    assert_eq!(closes("work/.git/hooks/pre-push"), Some("read_only"));
    assert_eq!(view.closes(Path::new("/dev/null")), None);
}

#[test]
fn a_command_beside_the_session_never_skips_what_closes_a_path() {
    let root = tempfile::tempdir().unwrap();
    for directory in ["home/keys", "home/cache"] {
        std::fs::create_dir_all(root.path().join(directory)).unwrap();
    }
    let view = view(
        root.path(),
        &[
            ("home/keys", Mount::Hidden),
            ("home/cache", Mount::Writable),
        ],
    );
    let plan = view.nested_arguments(Path::new("/w"));
    let kind = |text: &str| {
        let path = root.path().join(text).into_os_string();
        let at = plan.iter().rposition(|argument| *argument == path);
        // A test below `/tmp` is replaced as a whole.
        at.map(|at| plan[at - 2].to_str().unwrap().to_owned())
    };
    if !root.path().starts_with("/tmp") {
        assert_eq!(kind("home/keys").unwrap(), "--ro-bind");
        assert_eq!(kind("home/cache").unwrap(), "--bind-try");
    }
}
