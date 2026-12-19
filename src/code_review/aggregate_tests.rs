use super::*;
use std::fs;
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed in {}", dir.display());
}

fn init_repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.email", "matrix@example.invalid"]);
    git(dir, &["config", "user.name", "Matrix Test"]);
    fs::write(dir.join("tracked.rs"), "fn old() {}\n").unwrap();
    git(dir, &["add", "tracked.rs"]);
    git(dir, &["commit", "-qm", "initial"]);
}

fn add_linked_worktree(primary: &Path, linked: &Path) {
    git(
        primary,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            linked.to_str().unwrap(),
            "HEAD",
        ],
    );
}

#[test]
fn aggregate_worktrees_project_registered_checkouts_into_code_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("columbus");
    let linked = tmp.path().join("linked");
    let symlink_target = tmp.path().join("other-fs-symclone");
    init_repo(&dir);

    let gitignore = "\
# vasco:managed-clones:start
/external
/legacy
/symclone
/shadowed
/untracked-entry
# invalid entries must be rejected
/nested/path
/glob*
/wild?
/class[a]
/neg!
/.hidden
/.git
/..
/trailing/
/back\\slash
no-leading-slash
# vasco:managed-clones:end
";
    fs::write(dir.join(".gitignore"), gitignore).unwrap();
    fs::create_dir_all(dir.join("projects/tracked")).unwrap();
    fs::write(dir.join("projects/tracked/README.md"), "tracked\n").unwrap();
    fs::create_dir_all(dir.join("shadowed")).unwrap();
    fs::write(dir.join("shadowed/local.txt"), "local\n").unwrap();
    git(
        &dir,
        &["add", "-f", ".gitignore", "projects/tracked/README.md"],
    );
    git(&dir, &["commit", "-qm", "add managed clones registry"]);

    // Top-level registered clone (current Columbus layout).
    fs::create_dir_all(dir.join("external/src/nested")).unwrap();
    fs::write(dir.join("external/src/lib.rs"), "pub fn projected() {}\n").unwrap();
    fs::write(
        dir.join("external/src/nested/lib.rs"),
        "pub fn nested() {}\n",
    )
    .unwrap();
    fs::write(
        dir.join("external/mark.png"),
        [0x89, b'P', b'N', b'G', 0, 1, 2],
    )
    .unwrap();

    // Legacy fallback clone under projects/<name>.
    fs::create_dir_all(dir.join("projects/legacy/src")).unwrap();
    fs::write(
        dir.join("projects/legacy/src/lib.rs"),
        "pub fn legacy() {}\n",
    )
    .unwrap();

    // Symlinked clone pointing outside the primary checkout.
    fs::create_dir_all(symlink_target.join("src")).unwrap();
    fs::write(symlink_target.join("src/lib.rs"), "pub fn symlinked() {}\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&symlink_target, dir.join("symclone")).unwrap();

    // Escaping symlink inside a registered clone must stay unreachable.
    let outside = tmp.path().join("outside-secret.txt");
    fs::write(&outside, "secret\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, dir.join("external/escape.txt")).unwrap();

    // Unregistered sibling directory in the primary checkout.
    fs::create_dir_all(dir.join("unregistered")).unwrap();
    fs::write(dir.join("unregistered/secret"), "nope\n").unwrap();

    // Nested/dot/glob target directories exist on disk to prove the parser rejects them.
    fs::create_dir_all(dir.join("nested/path")).unwrap();
    fs::write(dir.join("nested/path/secret"), "nope\n").unwrap();
    fs::create_dir_all(dir.join(".hidden")).unwrap();
    fs::write(dir.join(".hidden/secret"), "nope\n").unwrap();

    // Primary checkout also has a remote-only file for the shadowed project.
    fs::write(dir.join("shadowed/projected.txt"), "projected\n").unwrap();

    add_linked_worktree(&dir, &linked);
    // Session-local directory named `shadowed` must win over projection.
    fs::create_dir_all(linked.join("shadowed")).unwrap();
    fs::write(linked.join("shadowed/local.txt"), "session-local\n").unwrap();

    let provider = LocalCodeProvider::new(&linked);

    // Root listing injects absent registered projects at top level, sorted by name.
    let root = provider.directory("", 100).unwrap();
    let names = root
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect::<Vec<_>>();
    assert!(names.contains(&"external"), "{names:?}");
    assert!(names.contains(&"legacy"), "{names:?}");
    #[cfg(unix)]
    assert!(names.contains(&"symclone"), "{names:?}");
    assert!(names.contains(&"shadowed"), "{names:?}");
    assert!(!names.contains(&"unregistered"), "{names:?}");
    assert!(!names.contains(&"untracked-entry"), "{names:?}");
    assert!(!names.contains(&"nested"), "{names:?}");
    assert!(!names.contains(&".hidden"), "{names:?}");
    assert!(!names.contains(&".git"), "{names:?}");
    let mut sorted_names = names.clone();
    sorted_names.sort();
    assert_eq!(names, sorted_names);

    let external_entry = root
        .entries
        .iter()
        .find(|entry| entry.name == "external")
        .unwrap();
    assert_eq!(external_entry.path, "external");
    assert!(external_entry.is_directory);

    // `projects` listing no longer injects registered names.
    let projects = provider.directory("projects", 100).unwrap();
    assert!(projects.entries.iter().any(|entry| entry.name == "tracked"));
    assert!(
        !projects
            .entries
            .iter()
            .any(|entry| entry.name == "external")
    );
    assert!(!projects.entries.iter().any(|entry| entry.name == "legacy"));

    // Top-level canonical virtual form: nested listings keep the 1-component prefix.
    let external = provider.directory("external", 100).unwrap();
    assert!(external.entries.iter().any(|e| e.path == "external/src"));
    let external_src = provider.directory("external/src", 100).unwrap();
    assert_eq!(external_src.entries[0].path, "external/src/nested");
    let external_nested = provider.directory("external/src/nested", 100).unwrap();
    assert_eq!(
        external_nested.entries[0].path,
        "external/src/nested/lib.rs"
    );

    // Legacy `projects/<name>/...` virtual form: nested listings keep the 2-component prefix.
    let legacy_external = provider.directory("projects/external", 100).unwrap();
    assert!(
        legacy_external
            .entries
            .iter()
            .any(|e| e.path == "projects/external/src")
    );
    let legacy_external_src = provider.directory("projects/external/src", 100).unwrap();
    assert_eq!(
        legacy_external_src.entries[0].path,
        "projects/external/src/nested"
    );
    let legacy_external_nested = provider
        .directory("projects/external/src/nested", 100)
        .unwrap();
    assert_eq!(
        legacy_external_nested.entries[0].path,
        "projects/external/src/nested/lib.rs"
    );

    // File read, raw file read, and language_buffer_key for both virtual forms.
    for path in ["external/src/lib.rs", "projects/external/src/lib.rs"] {
        let doc = provider.file(path).unwrap();
        assert_eq!(doc.path, path);
        assert_eq!(doc.text, "pub fn projected() {}\n");
        let (worktree, inner) = provider
            .language_buffer_key(path)
            .expect("projected files should lease against the registered checkout");
        assert_eq!(worktree, dir.join("external").canonicalize().unwrap());
        assert_eq!(inner, PathBuf::from("src/lib.rs"));
    }
    for path in ["external/mark.png", "projects/external/mark.png"] {
        let raw = provider.file_raw(path).unwrap();
        assert_eq!(raw.path, path);
        assert_eq!(raw.media_type, "image/png");
        assert_eq!(raw.bytes[1], b'P');
    }

    // Fallback to projects/<name> works for both virtual forms.
    assert_eq!(
        provider.file("legacy/src/lib.rs").unwrap().text,
        "pub fn legacy() {}\n"
    );
    assert_eq!(
        provider.file("projects/legacy/src/lib.rs").unwrap().text,
        "pub fn legacy() {}\n"
    );
    assert_eq!(
        provider.language_buffer_key("legacy/src/lib.rs"),
        Some((
            dir.join("projects/legacy").canonicalize().unwrap(),
            PathBuf::from("src/lib.rs"),
        ))
    );

    // Symlinked clone resolves and leases against its canonical target.
    #[cfg(unix)]
    {
        assert!(
            provider
                .directory("symclone", 100)
                .unwrap()
                .entries
                .iter()
                .any(|e| e.path == "symclone/src")
        );
        assert_eq!(
            provider.file("symclone/src/lib.rs").unwrap().text,
            "pub fn symlinked() {}\n"
        );
        assert_eq!(
            provider.language_buffer_key("symclone/src/lib.rs"),
            Some((
                symlink_target.canonicalize().unwrap(),
                PathBuf::from("src/lib.rs"),
            ))
        );
        assert!(provider.file("external/escape.txt").is_err());
        assert!(
            provider
                .language_buffer_key("external/escape.txt")
                .is_none()
        );
    }

    // Local directory wins over projection.
    assert_eq!(
        root.entries
            .iter()
            .filter(|entry| entry.name == "shadowed")
            .count(),
        1
    );
    assert_eq!(
        provider.file("shadowed/local.txt").unwrap().text,
        "session-local\n"
    );
    assert!(provider.file("shadowed/projected.txt").is_err());
    assert!(
        provider
            .directory("shadowed", 100)
            .unwrap()
            .entries
            .iter()
            .all(|entry| entry.name == "local.txt")
    );

    // Unregistered sibling, invalid registry entries, `.git`, and `..` remain unreachable.
    for blocked in [
        "unregistered/secret",
        "projects/unregistered/secret",
        "nested/path/secret",
        ".hidden/secret",
        ".git/config",
        "projects/.git/config",
        "external/../unregistered/secret",
        "../outside-secret.txt",
    ] {
        assert!(provider.file(blocked).is_err(), "{blocked} should fail");
        assert!(
            provider.language_buffer_key(blocked).is_none(),
            "{blocked} should not return buffer key"
        );
    }
    assert!(provider.directory(".git", 100).is_err());

    // Limit still truncates root listing and sets truncated flag.
    let limited = provider.directory("", 2).unwrap();
    assert_eq!(limited.entries.len(), 2);
    assert!(limited.truncated);

    // Session on the primary checkout itself has no duplicate entries.
    let primary_provider = LocalCodeProvider::new(&dir);
    let primary_root = primary_provider.directory("", 100).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for entry in &primary_root.entries {
        assert!(
            seen.insert(entry.name.as_str()),
            "duplicate entry {} in primary root listing",
            entry.name
        );
    }
    #[cfg(unix)]
    assert_eq!(
        primary_provider.file("symclone/src/lib.rs").unwrap().text,
        "pub fn symlinked() {}\n"
    );
}

#[test]
fn aggregate_registry_fails_closed_on_missing_markers_untracked_or_oversized_gitignore() {
    for (label, content, track) in [
        (
            "missing-end",
            "# vasco:managed-clones:start\n/external\n".to_owned(),
            true,
        ),
        (
            "missing-start",
            "/external\n# vasco:managed-clones:end\n".to_owned(),
            true,
        ),
        (
            "only-invalid",
            "# vasco:managed-clones:start\n/*.rs\n/.git\n/a/b\n# vasco:managed-clones:end\n"
                .to_owned(),
            true,
        ),
        (
            "untracked",
            "# vasco:managed-clones:start\n/external\n# vasco:managed-clones:end\n".to_owned(),
            false,
        ),
        (
            "oversized",
            format!(
                "# vasco:managed-clones:start\n/external\n# vasco:managed-clones:end\n{}",
                "#".repeat(64 * 1024 + 1)
            ),
            true,
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(label);
        let linked = tmp.path().join("linked");
        init_repo(&dir);
        fs::create_dir_all(dir.join("external")).unwrap();
        fs::write(dir.join("external/README.md"), "ext\n").unwrap();
        fs::write(dir.join(".gitignore"), content).unwrap();
        if track {
            git(&dir, &["add", "-f", ".gitignore"]);
            git(&dir, &["commit", "-qm", "registry"]);
        }
        add_linked_worktree(&dir, &linked);
        let provider = LocalCodeProvider::new(&linked);
        assert!(
            provider.aggregate_root.is_none(),
            "{label}: aggregate_root should be None"
        );
        let root = provider.directory("", 100).unwrap();
        assert!(
            !root.entries.iter().any(|entry| entry.name == "external"),
            "{label}: external should not be projected"
        );
        assert!(
            provider.file("external/README.md").is_err(),
            "{label}: external file should not resolve"
        );
    }
}
