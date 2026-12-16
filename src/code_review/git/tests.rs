use super::super::{CodeProvider as _, DiffScope, LocalCodeProvider};
use std::path::Path;
use std::process::Command;

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_line(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A repository with one commit of `f.txt`, which carries `attributes`.
fn repository(root: &Path, attributes: &str) {
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "cowboy@example.invalid"]);
    git(root, &["config", "user.name", "Cowboy Test"]);
    std::fs::write(root.join("f.txt"), "one\n").unwrap();
    std::fs::write(root.join(".gitattributes"), attributes).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "initial"]);
}

/// A program that records that it ran by creating a marker file, then fails.
fn marking_program(markers: &Path, name: &str) -> String {
    let program = markers.parent().unwrap().join(format!("{name}.sh"));
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\ntouch {}\nexit 1\n",
            markers.join(name).display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    program.display().to_string()
}

/// Each configured program records that it ran by creating a marker file.
fn hostile_repository(markers: &Path) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    repository(root, "f.txt filter=evil diff=evil\n");
    let marker = |name: &str| markers.join(name).display().to_string();
    for (key, value) in [
        (
            "core.fsmonitor",
            format!("touch {}; true", marker("fsmonitor")),
        ),
        (
            "filter.evil.clean",
            format!("touch {}; cat", marker("clean")),
        ),
        (
            "filter.evil.smudge",
            format!("touch {}; cat", marker("smudge")),
        ),
        (
            "filter.evil.process",
            format!("touch {}; false", marker("process")),
        ),
        (
            "diff.evil.textconv",
            format!("touch {}; cat", marker("textconv")),
        ),
        (
            "diff.evil.command",
            format!("touch {}; true", marker("external")),
        ),
        ("diff.external", marker("external")),
        ("log.showSignature", "true".to_owned()),
        ("gpg.program", marker("gpg")),
    ] {
        git(root, &["config", key, &value]);
    }
    let hooks = root.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("reference-transaction");
    std::fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", marker("hook"))).unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(root.join("f.txt"), "two\n").unwrap();
    dir
}

fn ran(markers: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(markers)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A directory for marker files, beside which marking programs may be written.
fn markers() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let markers = dir.path().join("ran");
    std::fs::create_dir(&markers).unwrap();
    (dir, markers)
}

#[test]
fn review_reads_start_no_repository_configured_program() {
    let (_scratch, markers) = markers();
    let dir = hostile_repository(&markers);
    let provider = LocalCodeProvider::new(dir.path());

    provider.manifest().unwrap();
    let changes = provider.changes(None).unwrap();
    assert!(changes.changes.iter().any(|change| change.path == "f.txt"));
    for scope in [DiffScope::Combined, DiffScope::Staged, DiffScope::Unstaged] {
        provider
            .diff_snapshot("f.txt", 3, true, scope, None)
            .unwrap();
    }
    let diff = provider
        .diff_snapshot("f.txt", 3, true, DiffScope::Combined, None)
        .unwrap();
    assert!(diff.text.contains("+two"), "{}", diff.text);
    let repository = provider.repository(None).unwrap();
    let head = &repository.commits[0].oid;
    provider.commit(head).unwrap();
    provider.commit_diff(head, "f.txt").unwrap();
    // The blob id Git would store for the worktree file, without its filter.
    let unfiltered = git_line(dir.path(), &["hash-object", "--no-filters", "--", "f.txt"]);
    assert_eq!(provider.file_blob("f.txt").unwrap().oid, unfiltered);

    assert_eq!(ran(&markers), Vec::<String>::new());
}

/// A repository marked as a partial clone whose promisor remote runs a marking
/// program, with the blob of HEAD's `f.txt` missing. Returns the repository,
/// the promisor it names, HEAD and that blob.
fn partial_clone_missing_a_blob(
    markers: &Path,
) -> (tempfile::TempDir, tempfile::TempDir, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    repository(root, "");
    std::fs::write(root.join("f.txt"), "two\n").unwrap();
    git(root, &["commit", "-qam", "second"]);
    let head = git_line(root, &["rev-parse", "HEAD"]);
    let blob = git_line(root, &["rev-parse", "HEAD:f.txt"]);
    std::fs::remove_file(root.join(".git/objects").join(&blob[..2]).join(&blob[2..])).unwrap();
    let promisor = tempfile::tempdir().unwrap();
    git(promisor.path(), &["init", "-q", "--bare"]);
    for (key, value) in [
        ("extensions.partialClone", "evil".to_owned()),
        ("remote.evil.url", promisor.path().display().to_string()),
        ("remote.evil.promisor", "true".to_owned()),
        (
            "remote.evil.uploadpack",
            format!(
                "touch {}; git-upload-pack",
                markers.join("uploadpack").display()
            ),
        ),
        (
            "core.sshCommand",
            format!("touch {}; false", markers.join("ssh").display()),
        ),
    ] {
        git(root, &["config", key, &value]);
    }
    (dir, promisor, head, blob)
}

/// A repository marked as a partial clone names the remote, and through it the
/// programs, that Git asks for an object it does not have.
#[test]
fn review_reads_fetch_no_missing_object() {
    let (_scratch, markers) = markers();
    let (dir, _promisor, head, blob) = partial_clone_missing_a_blob(&markers);
    let provider = LocalCodeProvider::new(dir.path());

    assert!(provider.blob(&blob).is_err());
    provider.commit(&head).unwrap();
    assert!(provider.commit_diff(&head, "f.txt").is_err());
    provider.changes(None).unwrap();
    let _ = provider.diff_snapshot("f.txt", 3, true, DiffScope::Combined, None);

    assert_eq!(ran(&markers), Vec::<String>::new());
}

/// A Git that predates `GIT_NO_LAZY_FETCH` ignores it. No read is allowed a
/// transport either, which stops the same fetch before it starts a program.
#[test]
fn no_read_is_allowed_a_transport() {
    let (_scratch, markers) = markers();
    let (dir, _promisor, _head, blob) = partial_clone_missing_a_blob(&markers);

    let output = super::command(dir.path(), &[])
        .env_remove("GIT_NO_LAZY_FETCH")
        .args(["cat-file", "blob", &blob])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let refusal = String::from_utf8_lossy(&output.stderr);
    assert!(refusal.contains("not allowed"), "{refusal}");
    assert_eq!(ran(&markers), Vec::<String>::new());
}

/// A driver name is bytes, not text. Its override has to carry the same bytes.
#[test]
fn review_reads_blank_a_filter_whose_name_is_not_text() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let (_scratch, markers) = markers();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    repository(root, "");
    std::fs::write(root.join(".gitattributes"), b"f.txt filter=\xff\n").unwrap();
    let configured = Command::new("git")
        .current_dir(root)
        .arg("config")
        .arg(OsStr::from_bytes(b"filter.\xff.clean"))
        .arg(format!("touch {}; cat", markers.join("clean").display()))
        .status()
        .unwrap();
    assert!(configured.success());
    std::fs::write(root.join("f.txt"), "two\n").unwrap();
    let provider = LocalCodeProvider::new(root);

    let changes = provider.changes(None).unwrap();
    assert!(changes.changes.iter().any(|change| change.path == "f.txt"));
    provider
        .diff_snapshot("f.txt", 3, true, DiffScope::Combined, None)
        .unwrap();
    provider.file_blob("f.txt").unwrap();

    assert_eq!(ran(&markers), Vec::<String>::new());
}

/// Options before the subcommand must not hide it from its protections.
#[test]
fn leading_global_options_keep_the_subcommand_protections() {
    let (_scratch, markers) = markers();
    let dir = hostile_repository(&markers);

    let status = super::git_output(
        dir.path(),
        &["--no-replace-objects", "status", "--porcelain=v1"],
        1 << 16,
    )
    .unwrap();
    assert!(String::from_utf8_lossy(&status).contains("f.txt"));
    let diff = super::git_output(
        dir.path(),
        &["--no-replace-objects", "diff", "--", "f.txt"],
        1 << 16,
    )
    .unwrap();
    assert!(String::from_utf8_lossy(&diff).contains("+two"));
    super::git_output(
        dir.path(),
        &["--no-replace-objects", "hash-object", "--", "f.txt"],
        128,
    )
    .unwrap();

    assert_eq!(ran(&markers), Vec::<String>::new());
}

/// A nested repository brings its own configuration. Review reports one whose
/// checked-out commit moved, and never compares its worktree or renders its
/// changes, which Git would do in a child process under that configuration.
#[test]
fn review_reads_run_no_nested_repository_program() {
    let (_scratch, markers) = markers();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    repository(root, "");
    for name in ["moved", "edited"] {
        let nested = root.join(name);
        std::fs::create_dir(&nested).unwrap();
        repository(&nested, "f.txt filter=inner diff=inner\n");
    }
    git(root, &["add", "moved", "edited"]);
    git(root, &["commit", "-qm", "nested repositories"]);
    // The outer repository records a second commit of `moved`, which then
    // moves once more; `edited` only gets an uncommitted change.
    let moved = root.join("moved");
    for text in ["two\n", "three\n"] {
        std::fs::write(moved.join("f.txt"), text).unwrap();
        git(&moved, &["commit", "-qam", "next"]);
        if text == "two\n" {
            git(root, &["commit", "-qam", "advance moved"]);
        }
    }
    let head = git_line(root, &["rev-parse", "HEAD"]);
    git(root, &["config", "diff.submodule", "diff"]);
    for name in ["moved", "edited"] {
        let nested = root.join(name);
        let marker = |kind: &str| markers.join(format!("{name}-{kind}")).display().to_string();
        for (key, value) in [
            (
                "filter.inner.clean",
                format!("touch {}; cat", marker("clean")),
            ),
            (
                "diff.inner.textconv",
                format!("touch {}; cat", marker("textconv")),
            ),
            (
                "core.fsmonitor",
                format!("touch {}; true", marker("fsmonitor")),
            ),
        ] {
            git(&nested, &["config", key, &value]);
        }
        std::fs::write(nested.join("f.txt"), "uncommitted\n").unwrap();
    }
    let provider = LocalCodeProvider::new(root);

    let changes = provider.changes(None).unwrap();
    let paths: Vec<&str> = changes
        .changes
        .iter()
        .map(|change| change.path.as_str())
        .collect();
    assert_eq!(paths, ["moved"]);
    // The moved commit is an unstaged change of the outer repository; the
    // uncommitted edit inside the nested one is not part of it.
    for scope in [DiffScope::Combined, DiffScope::Unstaged] {
        let diff = provider
            .diff_snapshot("moved", 3, true, scope, None)
            .unwrap();
        assert!(diff.text.contains("+Subproject commit"), "{}", diff.text);
        assert!(!diff.text.contains("-dirty"), "{}", diff.text);
    }
    let staged = provider
        .diff_snapshot("moved", 3, true, DiffScope::Staged, None)
        .unwrap();
    assert_eq!(staged.text, "");
    for scope in [DiffScope::Combined, DiffScope::Staged, DiffScope::Unstaged] {
        let edited = provider
            .diff_snapshot("edited", 3, true, scope, None)
            .unwrap();
        assert_eq!(edited.text, "");
    }
    provider.commit(&head).unwrap();
    let diff = provider.commit_diff(&head, "moved").unwrap();
    assert!(diff.text.contains("Subproject commit"), "{}", diff.text);

    assert_eq!(ran(&markers), Vec::<String>::new());
}

#[test]
fn review_fetch_runs_no_repository_configured_program() {
    let (_scratch, markers) = markers();
    let source = tempfile::tempdir().unwrap();
    repository(source.path(), "");
    let branch = git_line(source.path(), &["symbolic-ref", "--short", "HEAD"]);
    let clone = tempfile::tempdir().unwrap();
    git(
        clone.path(),
        &["clone", "-q", &source.path().display().to_string(), "."],
    );
    // The remote moves on and gains a tag; the clone has a tag of its own.
    std::fs::write(source.path().join("f.txt"), "two\n").unwrap();
    git(source.path(), &["commit", "-qam", "second"]);
    git(source.path(), &["tag", "remote-only"]);
    git(clone.path(), &["tag", "local-only"]);
    let advanced = git_line(source.path(), &["rev-parse", "HEAD"]);
    let tracked = git_line(clone.path(), &["rev-parse", "refs/remotes/origin/HEAD"]);

    let hooks = clone.path().join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("reference-transaction");
    std::fs::write(
        &hook,
        format!("#!/bin/sh\ntouch {}\n", markers.join("hook").display()),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // Git asks the alternate-refs lister only when the repository has an alternate.
    let alternate = tempfile::tempdir().unwrap();
    git(alternate.path(), &["init", "-q", "--bare"]);
    std::fs::write(
        clone.path().join(".git/objects/info/alternates"),
        format!("{}\n", alternate.path().join("objects").display()),
    )
    .unwrap();
    let marker = |name: &str| markers.join(name).display().to_string();
    for (key, value) in [
        (
            "remote.origin.uploadpack",
            format!("touch {}; git-upload-pack", marker("uploadpack")),
        ),
        (
            "core.alternateRefsCommand",
            format!("touch {}; true", marker("alternate-refs")),
        ),
        ("core.sshCommand", format!("touch {}; false", marker("ssh"))),
        ("core.gitProxy", marking_program(&markers, "proxy")),
        ("core.askPass", marking_program(&markers, "askpass")),
        (
            "credential.helper",
            format!("!touch {}", marker("credential")),
        ),
        // Neither tags nor other refs follow from configured pruning.
        ("fetch.prune", "true".to_owned()),
        ("fetch.pruneTags", "true".to_owned()),
        ("remote.origin.prune", "true".to_owned()),
        ("remote.origin.pruneTags", "true".to_owned()),
    ] {
        git(clone.path(), &["config", key, &value]);
    }
    let review = format!("refs/matrix/review/origin/{branch}");
    let fetch = || {
        super::git_fetch(
            clone.path(),
            "origin",
            &format!("+refs/heads/{branch}:{review}"),
        )
    };

    fetch().unwrap();
    assert_eq!(ran(&markers), Vec::<String>::new());
    // Only the named ref was written.
    assert_eq!(git_line(clone.path(), &["rev-parse", &review]), advanced);
    assert_eq!(
        git_line(clone.path(), &["rev-parse", "refs/remotes/origin/HEAD"]),
        tracked
    );
    assert_eq!(git_line(clone.path(), &["tag", "--list"]), "local-only");

    // Nothing answers on this port, so a transport that reaches for another
    // host fails at once unless a repository program takes its place.
    for url in ["ssh://git@127.0.0.1:1/x.git", "git://127.0.0.1:1/x.git"] {
        git(clone.path(), &["config", "remote.origin.url", url]);
        assert!(fetch().is_err(), "{url}");
    }
    assert_eq!(ran(&markers), Vec::<String>::new());
}

fn settings(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

#[test]
fn only_user_and_system_configuration_is_trusted() {
    let listed = b"system\0core.sshcommand\nssh -4\0\
                   global\0credential.https://example.test.helper\n\0\
                   global\0credential.https://example.test.helper\n!helper\0\
                   local\0core.sshcommand\nevil\0\
                   worktree\0credential.helper\n!evil\0\
                   command\0core.askpass\nevil\0\
                   global\0core.askpass\0";
    assert_eq!(
        super::trusted_settings(listed),
        settings(&[
            ("core.sshcommand", "ssh -4"),
            ("credential.https://example.test.helper", ""),
            ("credential.https://example.test.helper", "!helper"),
            ("core.askpass", ""),
        ])
    );
    assert!(super::trusted_settings(b"").is_empty());
}

#[test]
fn a_fetch_pins_every_transport_program() {
    // Nothing is configured anywhere: Git's own defaults, stated explicitly.
    let plain = super::transport(&[], "origin", |_| None);
    assert_eq!(
        plain,
        super::Transport {
            overrides: settings(&[
                ("credential.helper", ""),
                ("core.alternaterefscommand", "true"),
            ]),
            upload_pack: "git-upload-pack".to_owned(),
            environment: vec![
                ("GIT_SSH_COMMAND", "ssh".to_owned()),
                ("GIT_ASKPASS", String::new()),
                ("GIT_PROXY_COMMAND", String::new()),
            ],
            protocols: "https:ssh:git:file",
        }
    );

    // User and system configuration keep their say, in Git's order: the last
    // value of a setting, the first `uploadpack` of this remote only, and
    // every credential helper after the reset.
    let trusted = settings(&[
        ("core.sshcommand", "ssh -4"),
        ("core.sshcommand", "ssh -6"),
        ("core.askpass", "/trusted/askpass"),
        ("core.alternaterefscommand", "/trusted/refs"),
        ("credential.helper", "cache"),
        ("credential.https://example.test.helper", ""),
        ("credential.https://example.test.helper", "!helper"),
        ("remote.other.uploadpack", "other-pack"),
        ("remote.origin.uploadpack", "first-pack"),
        ("remote.origin.uploadpack", "second-pack"),
        ("core.gitproxy", "proxy for example.test"),
    ]);
    let configured = super::transport(&trusted, "origin", |_| None);
    assert_eq!(
        configured.overrides,
        settings(&[
            ("credential.helper", ""),
            ("credential.helper", "cache"),
            ("credential.https://example.test.helper", ""),
            ("credential.https://example.test.helper", "!helper"),
            ("core.alternaterefscommand", "/trusted/refs"),
        ])
    );
    assert_eq!(configured.upload_pack, "first-pack");
    assert_eq!(
        configured.environment,
        [
            ("GIT_SSH_COMMAND", "ssh -6".to_owned()),
            ("GIT_ASKPASS", "/trusted/askpass".to_owned()),
        ]
    );
    // A trusted proxy rule cannot be pinned for every host.
    assert_eq!(configured.protocols, "https:ssh:file");

    // What the Controller's environment already decides is left alone, and
    // the fallbacks Git itself would use stay in effect.
    let inherited = super::transport(&trusted, "origin", |name| {
        matches!(
            name,
            "GIT_SSH_COMMAND" | "GIT_ASKPASS" | "GIT_PROXY_COMMAND"
        )
        .then(|| "inherited".to_owned())
    });
    assert!(inherited.environment.is_empty());
    assert_eq!(inherited.protocols, "https:ssh:git:file");
    let fallbacks = super::transport(&[], "origin", |name| match name {
        "GIT_SSH" => Some("/opt/it's ssh".to_owned()),
        "SSH_ASKPASS" => Some("/usr/bin/ssh-askpass".to_owned()),
        _ => None,
    });
    assert_eq!(
        fallbacks.environment,
        [
            ("GIT_SSH_COMMAND", r"'/opt/it'\''s ssh'".to_owned()),
            ("GIT_ASKPASS", "/usr/bin/ssh-askpass".to_owned()),
            ("GIT_PROXY_COMMAND", String::new()),
        ]
    );
}

#[test]
fn session_base_supports_canonical_legacy_precedence_and_rejects_conflict() {
    use std::fs;

    use crate::code_review::{
        CANONICAL_SESSION_BASE_REF_PREFIX, CANONICAL_SESSION_BRANCH_PREFIX, CodeProvider as _,
        LEGACY_SESSION_BASE_REF_PREFIX, LEGACY_SESSION_BRANCH_PREFIX, LocalCodeProvider,
        select_session_base_comparison,
    };

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.name", "Test"]);
    git(dir, &["config", "user.email", "test@example.invalid"]);
    fs::write(dir.join("tracked.rs"), "fn first() {}\n").unwrap();
    git(dir, &["add", "tracked.rs"]);
    git(dir, &["commit", "-qm", "first"]);
    let first = git_line(dir, &["rev-parse", "HEAD"]);
    fs::write(dir.join("tracked.rs"), "fn second() {}\n").unwrap();
    git(dir, &["commit", "-qam", "second"]);
    let second = git_line(dir, &["rev-parse", "HEAD"]);
    let provider = LocalCodeProvider::new(dir);

    let id = "sess-dual";
    let canonical_branch = format!("{CANONICAL_SESSION_BRANCH_PREFIX}{id}");
    let legacy_branch = format!("{LEGACY_SESSION_BRANCH_PREFIX}{id}");
    let canonical_base = format!("{CANONICAL_SESSION_BASE_REF_PREFIX}{id}");
    let legacy_base = format!("{LEGACY_SESSION_BASE_REF_PREFIX}{id}");

    git(dir, &["checkout", "-qb", &canonical_branch]);
    git(dir, &["update-ref", &canonical_base, &first]);
    let changes = provider.changes(None).unwrap();
    assert!(
        changes
            .comparisons
            .iter()
            .any(|item| item.reference == canonical_base)
    );
    assert_eq!(
        select_session_base_comparison(&changes.comparisons),
        Some(canonical_base.as_str())
    );
    let diff = provider.changes(Some(&canonical_base)).unwrap();
    assert_eq!(diff.changes.len(), 1);
    assert_eq!(diff.changes[0].path, "tracked.rs");

    // Same-commit dual refs prefer canonical.
    git(dir, &["update-ref", &legacy_base, &first]);
    let changes = provider.changes(None).unwrap();
    assert_eq!(
        select_session_base_comparison(&changes.comparisons),
        Some(canonical_base.as_str())
    );

    // Divergent dual session-base refs fail closed.
    git(dir, &["update-ref", &legacy_base, &second]);
    let err = provider.changes(None).unwrap_err();
    assert!(err.contains("ambiguous conflicting session base refs"));

    // Legacy branch + legacy base ref alone still works cleanly.
    git(dir, &["update-ref", "-d", &canonical_base]);
    git(dir, &["checkout", "-qb", &legacy_branch, &second]);
    git(dir, &["update-ref", &legacy_base, &first]);
    let changes = provider.changes(None).unwrap();
    assert_eq!(
        select_session_base_comparison(&changes.comparisons),
        Some(legacy_base.as_str())
    );
    let diff = provider.changes(Some(&legacy_base)).unwrap();
    assert_eq!(diff.changes.len(), 1);
}

#[test]
fn review_refs_prefer_canonical_and_fall_back_to_legacy() {
    use std::fs;

    use super::session_refs::{freshest_review_reference, review_fetched_at_ms};
    use crate::code_review::{
        CANONICAL_REVIEW_REF_PREFIX, LEGACY_REVIEW_REF_PREFIX, LocalCodeProvider,
    };

    let temp = tempfile::tempdir().unwrap();
    let upstream = temp.path().join("upstream");
    let clone = temp.path().join("clone");
    fs::create_dir_all(&upstream).unwrap();
    git(&upstream, &["init", "-q", "-b", "main"]);
    git(&upstream, &["config", "user.name", "Test"]);
    git(&upstream, &["config", "user.email", "test@example.invalid"]);
    fs::write(upstream.join("tracked.rs"), "fn first() {}\n").unwrap();
    git(&upstream, &["add", "tracked.rs"]);
    git(&upstream, &["commit", "-qm", "first"]);
    let first = git_line(&upstream, &["rev-parse", "HEAD"]);
    fs::write(upstream.join("tracked.rs"), "fn second() {}\n").unwrap();
    git(&upstream, &["commit", "-qam", "second"]);
    git(
        temp.path(),
        &[
            "clone",
            "-q",
            upstream.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let tracked = "refs/remotes/origin/main";
    let canonical_review = format!("{CANONICAL_REVIEW_REF_PREFIX}origin/main");
    let legacy_review = format!("{LEGACY_REVIEW_REF_PREFIX}origin/main");

    // Advance upstream once and fetch into legacy review ref only.
    fs::write(upstream.join("tracked.rs"), "fn third() {}\n").unwrap();
    git(&upstream, &["commit", "-qam", "third"]);
    let third = git_line(&upstream, &["rev-parse", "HEAD"]);
    git(
        &clone,
        &[
            "fetch",
            "-q",
            "origin",
            &format!("+refs/heads/main:{legacy_review}"),
        ],
    );

    let provider = LocalCodeProvider::new(&clone);
    assert_eq!(freshest_review_reference(&clone, tracked), legacy_review);
    assert!(review_fetched_at_ms(&clone, tracked).is_some());
    let target = provider
        .tracked_reference(tracked.to_owned(), "origin".to_owned())
        .unwrap();
    assert_eq!((target.ahead, target.behind), (0, 1));

    // provider.fetch_comparison writes canonical refs/matrix/review/* without deleting legacy.
    fs::write(upstream.join("tracked.rs"), "fn fourth() {}\n").unwrap();
    git(&upstream, &["commit", "-qam", "fourth"]);
    let fourth = git_line(&upstream, &["rev-parse", "HEAD"]);
    let fetched = provider.fetch_comparison(tracked).unwrap();
    assert_eq!(fetched.oid, fourth);
    assert_eq!(git_line(&clone, &["rev-parse", &canonical_review]), fourth);
    assert_eq!(git_line(&clone, &["rev-parse", &legacy_review]), third);
    assert_eq!(freshest_review_reference(&clone, tracked), canonical_review);
    assert_ne!(first, fourth);
}

#[test]
fn select_session_base_comparison_prefers_canonical_over_legacy() {
    use crate::code_review::{
        CANONICAL_SESSION_BASE_REF_PREFIX, GitComparison, LEGACY_SESSION_BASE_REF_PREFIX,
        select_session_base_comparison,
    };

    let canonical = format!("{CANONICAL_SESSION_BASE_REF_PREFIX}sess-1");
    let legacy = format!("{LEGACY_SESSION_BASE_REF_PREFIX}sess-1");
    let both = vec![
        GitComparison {
            reference: legacy.clone(),
            label: "session start".to_owned(),
        },
        GitComparison {
            reference: canonical.clone(),
            label: "session start".to_owned(),
        },
    ];
    assert_eq!(
        select_session_base_comparison(&both),
        Some(canonical.as_str())
    );
    let legacy_only = vec![GitComparison {
        reference: legacy.clone(),
        label: "session start".to_owned(),
    }];
    assert_eq!(
        select_session_base_comparison(&legacy_only),
        Some(legacy.as_str())
    );
}
