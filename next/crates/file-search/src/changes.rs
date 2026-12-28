//! What a checkout changed against its last commit or the start of its
//! session. Names follow the rules of the search, others are only counted.
use std::{
    collections::{BTreeMap, BTreeSet},
    hash::{DefaultHasher, Hash as _, Hasher as _},
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use serde_json::{Value, json};

use crate::{
    git::Repository,
    place::{ABSENT, CLOSED, open, plain, secret, shown},
    view::CHANGED,
};

const ENTRIES: usize = 500;
/// Names which are looked at. A larger change is shown in part.
const NAMES: usize = 5000;
const LIST_BYTES: usize = 4 * 1024 * 1024;
const DIFF_BYTES: usize = 256 * 1024;
const DIFF: [&str; 8] = [
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--ignore-submodules=all",
    "--submodule=short",
    "--relative",
    "-M",
];

struct Change {
    status: &'static str,
    old: Option<String>,
    lines: Option<(u64, u64)>,
}

pub fn changes(root: &Path, roots: &[PathBuf], base: bool) -> Result<Value> {
    let git = Repository::of(root, roots)?;
    let start = git.base();
    let from = match &start {
        Some(start) if base => start.clone(),
        _ => git.head()?,
    };
    let list = [&DIFF[..], &["--raw", "--numstat", "-z", &from, "--", "."]].concat();
    let listed = git.run(&list, b"", LIST_BYTES)?;
    let mut found = parsed(&listed.data);
    let others = [
        "ls-files",
        "--others",
        "--exclude-standard",
        "-z",
        "--",
        ".",
    ];
    let others = git.run(&others, b"", LIST_BYTES)?;
    let mut truncated = listed.cut || others.cut;
    for path in records(&others.data).filter(|path| plain(path)) {
        found.entry(path.to_owned()).or_insert(Change {
            status: "untracked",
            old: None,
            lines: None,
        });
    }
    if found.len() > NAMES {
        truncated = true;
        let after = found.keys().nth(NAMES).cloned().unwrap_or_default();
        found.split_off(&after);
    }
    let total = found.len();
    let seen = visible(&git, root, found.keys().map(String::as_str))?;
    found.retain(|path, _| seen.contains(path));
    let hidden = total - found.len();
    truncated |= found.len() > ENTRIES;
    // An old name follows the same rules.
    let old = found.values().filter_map(|change| change.old.as_deref());
    let old = visible(&git, root, old)?;
    let mut all = DefaultHasher::new();
    let entries: Vec<_> = (found.into_iter())
        .take(ENTRIES)
        .map(|(path, change)| {
            let mark = mark(root, &path, &from);
            (&path, &mark, change.status).hash(&mut all);
            let mut entry = json!({"path": path, "status": change.status, "mark": mark});
            if let Some(name) = change.old.filter(|name| old.contains(name)) {
                entry["old"] = name.into();
            }
            if let Some((added, removed)) = change.lines {
                entry["added"] = added.into();
                entry["removed"] = removed.into();
            }
            entry
        })
        .collect();
    (hidden, truncated, &from).hash(&mut all);
    Ok(json!({
        "entries": entries,
        "truncated": truncated,
        "hidden": hidden,
        "base": start.is_some(),
        "revision": format!("{:016x}", all.finish()),
    }))
}

pub struct Wanted<'a> {
    pub path: &'a str,
    pub old: Option<&'a str>,
    pub base: bool,
    pub context: u32,
    pub whitespace: bool,
}

pub fn diff(root: &Path, roots: &[PathBuf], wanted: &Wanted) -> Result<Value> {
    let Wanted { path, old, .. } = *wanted;
    for name in [Some(path), old].into_iter().flatten() {
        ensure!(!name.is_empty() && plain(name), ABSENT);
        ensure!(!secret(name), CLOSED);
    }
    let git = Repository::of(root, roots)?;
    let names = [Some(path), old].into_iter().flatten();
    let seen = visible(&git, root, names.clone())?;
    ensure!(names.clone().all(|name| seen.contains(name)), ABSENT);
    for name in names.filter(|name| root.join(name).symlink_metadata().is_ok()) {
        open(root, name)?;
    }
    let from = if wanted.base {
        git.base().ok_or_else(|| anyhow::anyhow!(ABSENT))?
    } else {
        git.head()?
    };
    let before = mark(root, path, &from);
    let context = format!("--unified={}", wanted.context.min(100));
    let space: &[&str] = if wanted.whitespace { &[] } else { &["-w"] };
    let mut arguments = [&DIFF[..], &[&context], space, &[&from, "--", path]].concat();
    arguments.extend(old);
    let mut output = git.run(&arguments, b"", DIFF_BYTES)?;
    if output.data.is_empty() && open(root, path).is_ok() {
        let tracked = git.run(&["ls-files", "-z", "--", path], b"", DIFF_BYTES)?;
        if tracked.data.is_empty() {
            let new = [
                &["diff", "--no-index"],
                &DIFF[1..4],
                &["--", "/dev/null", path],
            ]
            .concat();
            output = git.run(&new, b"", DIFF_BYTES)?;
        }
    }
    ensure!(mark(root, path, &from) == before, CHANGED);
    if output.cut {
        let whole = output.data.iter().rposition(|byte| *byte == b'\n');
        output.data.truncate(whole.map_or(0, |at| at + 1));
    }
    let mut text = String::from_utf8_lossy(&output.data).into_owned();
    // Replaced characters are longer than the bytes they stand for.
    if text.len() > 2 * DIFF_BYTES {
        text.truncate(text.floor_char_boundary(2 * DIFF_BYTES));
        output.cut = true;
    }
    Ok(json!({"text": text, "limited": output.cut, "mark": before}))
}

/// Another content on one of the two sides has another mark.
fn mark(root: &Path, path: &str, from: &str) -> String {
    let mut mark = DefaultHasher::new();
    from.hash(&mut mark);
    if let Ok(data) = root.join(path).symlink_metadata() {
        let times = (
            data.mtime(),
            data.mtime_nsec(),
            data.ctime(),
            data.ctime_nsec(),
        );
        (data.ino(), data.len(), data.mode(), times).hash(&mut mark);
    }
    format!("{:016x}", mark.finish())
}

/// Files of the checkout as the search would show them, and gone ones which
/// are neither hidden nor ignored.
pub(crate) fn visible<'a>(
    git: &Repository,
    root: &Path,
    names: impl Iterator<Item = &'a str>,
) -> Result<BTreeSet<String>> {
    let (here, gone): (Vec<_>, Vec<_>) = names
        .filter(|name| plain(name))
        .partition(|name| root.join(name).symlink_metadata().is_ok());
    let mut seen = BTreeSet::new();
    if !here.is_empty() {
        let wanted = here.iter().map(PathBuf::from).collect();
        for (path, directory) in shown(root, &wanted, false)? {
            if !directory && let Some(path) = path.to_str() {
                seen.insert(path.to_owned());
            }
        }
    }
    let gone: Vec<_> = (gone.into_iter())
        .filter(|name| !name.split('/').any(|part| part.starts_with('.')))
        .collect();
    if !gone.is_empty() {
        // The prefix keeps a leading `:` a plain character.
        let input: String = gone.iter().map(|name| format!("./{name}\0")).collect();
        let ignored = ["check-ignore", "--no-index", "-z", "--stdin"];
        let ignored = git.run(&ignored, input.as_bytes(), LIST_BYTES)?;
        let ignored: BTreeSet<_> = records(&ignored.data)
            .filter_map(|name| name.strip_prefix("./"))
            .collect();
        let kept = gone.into_iter().filter(|name| !ignored.contains(name));
        seen.extend(kept.map(str::to_owned));
    }
    Ok(seen)
}

/// Records that are text. Another name cannot be asked for either.
fn records(data: &[u8]) -> impl Iterator<Item = &str> {
    data.split_inclusive(|byte| *byte == 0)
        .filter_map(|part| std::str::from_utf8(part.strip_suffix(&[0])?).ok())
}

/// `:100644 100644 1a2b 3c4d M` with its names, then `3\t1\t` with them.
fn parsed(data: &[u8]) -> BTreeMap<String, Change> {
    let mut found = BTreeMap::new();
    let mut parts = data
        .split(|byte| *byte == 0)
        .map(|part| std::str::from_utf8(part).unwrap_or("\n"));
    while let Some(part) = parts.next() {
        if let Some(raw) = part.strip_prefix(':') {
            let status = raw.rsplit(' ').next().unwrap_or_default();
            let old = (status.starts_with(['R', 'C']))
                .then(|| parts.next().map(str::to_owned))
                .flatten();
            let Some(path) = parts.next().filter(|path| plain(path)) else {
                continue;
            };
            let status = match status.as_bytes().first() {
                Some(b'A' | b'C') => "added",
                Some(b'D') => "deleted",
                Some(b'R') => "renamed",
                Some(b'U') => "conflicted",
                _ => "modified",
            };
            let old = old.filter(|name| status == "renamed" && plain(name));
            let change = Change {
                status,
                old,
                lines: None,
            };
            // An open conflict is listed a second time as a change.
            match found.get(path) {
                Some(Change {
                    status: "conflicted",
                    ..
                }) => {}
                _ => drop(found.insert(path.to_owned(), change)),
            }
        } else {
            let mut fields = part.splitn(3, '\t');
            let (added, removed) = (fields.next(), fields.next());
            let Some(name) = fields.next() else { continue };
            let path = if name.is_empty() {
                parts.next();
                parts.next().unwrap_or_default()
            } else {
                name
            };
            let count = |field: Option<&str>| field?.parse().ok();
            if let Some(change) = found.get_mut(path) {
                change.lines = count(added).zip(count(removed));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::NO_GIT;
    use std::{fs, os::unix::fs::symlink, process::Command};

    /// A repository, a checkout of it with a recorded start, and the
    /// directory of all checkouts.
    struct Place {
        _keep: tempfile::TempDir,
        top: PathBuf,
        root: PathBuf,
        roots: Vec<PathBuf>,
    }

    fn git(at: &Path, arguments: &[&str]) {
        let done = Command::new("git")
            .current_dir(at)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(["-c", "user.name=t", "-c", "user.email=t@t.invalid"])
            .args(arguments)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "{arguments:?} {said}");
    }

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (name, text) in files {
            fs::create_dir_all(root.join(name).parent().unwrap()).unwrap();
            fs::write(root.join(name), text).unwrap();
        }
    }

    fn place(format: &str) -> Place {
        let keep = tempfile::tempdir().unwrap();
        let top = keep.path().canonicalize().unwrap();
        let source = top.join("source");
        fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q", "-b", "main", format]);
        write(
            &source,
            &[
                ("README.md", "one\ntwo\nthree\n"),
                ("src/old name.rs", "a\nb\nc\nd\ne\nf\n"),
                ("gone.txt", "gone\n"),
                (":(top)odd*.txt", "odd\n"),
                ("local.key", "private\n"),
                ("server.pem", "private\n"),
                (".hidden/file", "hidden\n"),
                ("sub/deep.txt", "deep\n"),
            ],
        );
        git(&source, &["add", "."]);
        git(&source, &["commit", "-q", "-m", "first"]);
        let root = top.join("trees/n-one");
        fs::create_dir(top.join("trees")).unwrap();
        let tree = root.to_str().unwrap();
        git(&source, &["worktree", "add", "-q", "-b", "one", tree]);
        git(
            &source,
            &["update-ref", "refs/matrix/session-bases/n-one", "HEAD"],
        );
        Place {
            _keep: keep,
            roots: vec![top.join("trees")],
            top,
            root,
        }
    }

    impl Place {
        fn list(&self, base: bool) -> Value {
            changes(&self.root, &self.roots, base).unwrap()
        }
        fn rows(&self, base: bool) -> Vec<String> {
            let list = self.list(base);
            let text = |value: &Value| value.as_str().unwrap_or("-").to_owned();
            (list["entries"].as_array().unwrap().iter())
                .map(|row| {
                    let lines = format!("{}/{}", row["added"], row["removed"]);
                    [
                        text(&row["status"]),
                        text(&row["path"]),
                        text(&row["old"]),
                        lines,
                    ]
                    .join(" ")
                })
                .collect()
        }
        fn diff(&self, path: &str) -> Result<String> {
            self.diff_of(path, None, false)
        }
        fn diff_of(&self, path: &str, old: Option<&str>, base: bool) -> Result<String> {
            let wanted = Wanted {
                path,
                old,
                base,
                context: 3,
                whitespace: true,
            };
            let shown = diff(&self.root, &self.roots, &wanted)?;
            Ok(shown["text"].as_str().unwrap().to_owned())
        }
    }

    #[test]
    fn lists_changes_since_the_last_commit_and_since_the_start() {
        for format in ["--object-format=sha1", "--object-format=sha256"] {
            let place = place(format);
            let root = &place.root;
            if format.ends_with("256") {
                // Not recorded: then the log of the checkout has it.
                let known = "refs/matrix/session-bases/n-one";
                git(root, &["update-ref", "-d", known]);
            }
            assert_eq!(place.list(true)["entries"], json!([]));
            write(root, &[("README.md", "one\n2\nthree\n")]);
            git(root, &["commit", "-q", "-am", "second"]);
            git(root, &["mv", "src/old name.rs", "src/new.rs"]);
            for name in ["gone.txt", ":(top)odd*.txt"] {
                fs::remove_file(root.join(name)).unwrap();
            }
            write(root, &[("two words.txt", "x\ny\n"), ("logo.bin", "a\0b")]);
            assert_eq!(
                place.rows(false),
                [
                    "deleted :(top)odd*.txt - 0/1",
                    "deleted gone.txt - 0/1",
                    "untracked logo.bin - null/null",
                    "renamed src/new.rs src/old name.rs 0/0",
                    "untracked two words.txt - null/null",
                ]
            );
            assert_eq!(place.rows(true)[1], "modified README.md - 1/1");
            assert_eq!(place.list(true)["base"], true);
            let text = place.diff_of("README.md", None, true).unwrap();
            assert!(text.contains("\n-two\n+2\n"), "{text}");
            assert_eq!(place.diff("README.md").unwrap(), "");
            assert!(place.diff(":(top)odd*.txt").unwrap().contains("\n-odd\n"));
            assert!(place.diff("gone.txt").unwrap().contains("\n-gone\n"));
            let text = place.diff("two words.txt").unwrap();
            assert!(
                text.contains("new file mode") && text.ends_with("+x\n+y\n"),
                "{text}"
            );
            assert!(place.diff("logo.bin").unwrap().contains("Binary files"));
            let text = place.diff_of("src/new.rs", Some("src/old name.rs"), false);
            assert!(text.unwrap().contains("rename from src/old name.rs"));
        }
    }

    #[test]
    fn a_change_moves_the_marks_and_a_large_diff_is_cut() {
        let place = place("--object-format=sha1");
        write(&place.root, &[("README.md", "1\n")]);
        let first = place.list(false);
        assert_eq!(first, place.list(false));
        write(&place.root, &[("README.md", &"line\n".repeat(200_000))]);
        let second = place.list(false);
        assert_ne!(first["revision"], second["revision"]);
        assert_ne!(first["entries"][0]["mark"], second["entries"][0]["mark"]);
        let wanted = Wanted {
            path: "README.md",
            old: None,
            base: false,
            context: 3,
            whitespace: true,
        };
        let shown = diff(&place.root, &place.roots, &wanted).unwrap();
        assert_eq!(shown["limited"], true);
        assert_eq!(shown["mark"], second["entries"][0]["mark"]);
        let text = shown["text"].as_str().unwrap();
        assert!(text.len() <= DIFF_BYTES && text.ends_with("+line\n"));
    }

    #[test]
    fn a_checkout_inside_a_repository_shows_its_own_part() {
        let place = place("--object-format=sha1");
        write(
            &place.root,
            &[("sub/deep.txt", "new\n"), ("README.md", "new\n")],
        );
        let sub = place.root.join("sub");
        let list = changes(&sub, &place.roots, true).unwrap();
        assert_eq!(list["entries"].as_array().unwrap().len(), 1);
        assert_eq!(list["entries"][0]["path"], "deep.txt");
        let wanted = Wanted {
            path: "deep.txt",
            old: None,
            base: true,
            context: 3,
            whitespace: true,
        };
        let shown = diff(&sub, &place.roots, &wanted).unwrap();
        assert!(shown["text"].as_str().unwrap().contains("+new"));
    }

    #[test]
    fn names_the_search_hides_are_counted_and_stay_closed() {
        let place = place("--object-format=sha1");
        let root = &place.root;
        write(root, &[(".gitignore", "*.key\nbuilt/\n")]);
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "rules"]);
        write(
            root,
            &[
                ("local.key", "changed"),
                ("server.pem", "changed"),
                (".hidden/file", "changed"),
                ("built/out.txt", "built"),
                (".env", "secret"),
                ("two\nlines.txt", "x"),
            ],
        );
        fs::remove_file(root.join("README.md")).unwrap();
        symlink("/etc/hostname", root.join("README.md")).unwrap();
        fs::remove_file(root.join("sub/deep.txt")).unwrap();
        fs::remove_dir(root.join("sub")).unwrap();
        fs::create_dir(place.top.join("outside")).unwrap();
        fs::write(place.top.join("outside/deep.txt"), "outside").unwrap();
        symlink(place.top.join("outside"), root.join("sub")).unwrap();
        // A changed secret is named, its content is not.
        assert_eq!(place.rows(false), ["modified server.pem - 1/1"]);
        assert!(place.list(false)["hidden"].as_u64().unwrap() >= 4);
        fs::hard_link(place.top.join("outside/deep.txt"), root.join("hard.txt")).unwrap();
        for path in [
            "local.key",
            "server.pem",
            ".hidden/file",
            ".env",
            "built/out.txt",
            "README.md",
            "sub/deep.txt",
            "hard.txt",
            "two\nlines.txt",
            "../../source/README.md",
            "/etc/hostname",
            ":(top)README.md",
            "",
            "absent",
        ] {
            let shown = place.diff(path);
            assert!(
                shown.as_deref().map_or(true, str::is_empty),
                "{path}: {shown:?}"
            );
        }
        fs::remove_file(root.join("local.key")).unwrap();
        fs::remove_file(root.join(".hidden/file")).unwrap();
        assert!(place.diff("local.key").is_err() && place.diff(".hidden/file").is_err());
        assert_eq!(place.diff("server.pem").unwrap_err().to_string(), CLOSED);
    }

    #[test]
    fn nothing_a_repository_names_is_started() {
        let place = place("--object-format=sha1");
        let (root, source) = (&place.root, place.top.join("source"));
        let ran = place.top.join("ran");
        let program = place.top.join("program");
        fs::write(
            &program,
            format!("#!/bin/sh\ntouch {}\ncat\n", ran.display()),
        )
        .unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        fs::set_permissions(&program, mode).unwrap();
        let start = program.to_str().unwrap();
        write(
            root,
            &[
                (".gitattributes", "* filter=evil diff=evil\n"),
                ("README.md", "changed\n"),
                ("fresh.txt", "fresh\n"),
            ],
        );
        fs::create_dir_all(source.join(".git/hooks")).unwrap();
        for hook in [
            "post-index-change",
            "fsmonitor-watchman",
            "reference-transaction",
        ] {
            fs::copy(&program, source.join(".git/hooks").join(hook)).unwrap();
        }
        for name in [
            "filter.evil.clean",
            "filter.evil.smudge",
            "filter.evil.process",
            "diff.evil.command",
            "diff.evil.textconv",
            "diff.external",
            "core.fsmonitor",
            "core.pager",
            "pager.diff",
            "core.sshCommand",
            "core.alternateRefsCommand",
            "core.gitProxy",
        ] {
            git(&source, &["config", name, start]);
        }
        git(&source, &["config", "extensions.partialClone", "origin"]);
        git(
            &source,
            &["config", "remote.origin.url", &format!("ext::{start}")],
        );
        git(&source, &["config", "protocol.ext.allow", "always"]);
        assert_eq!(
            place.rows(true),
            [
                "modified README.md - 1/3",
                "untracked fresh.txt - null/null"
            ]
        );
        assert!(place.diff("README.md").unwrap().contains("+changed"));
        assert!(place.diff("fresh.txt").unwrap().contains("+fresh"));
        assert!(!ran.exists());
        // An object that is not here is an error, not a transfer.
        let mut name = Command::new("git");
        name.current_dir(root).args(["rev-parse", "HEAD:README.md"]);
        let id = String::from_utf8(name.output().unwrap().stdout).unwrap();
        fs::remove_file(
            source
                .join(".git/objects")
                .join(&id[..2])
                .join(id[2..].trim()),
        )
        .unwrap();
        assert!(place.diff("README.md").is_err());
        assert!(!ran.exists());
    }

    #[test]
    fn only_the_repository_that_knows_the_checkout() {
        let place = place("--object-format=sha1");
        let refused = |root: &Path| {
            let error = changes(root, &place.roots, false).unwrap_err();
            assert_eq!(error.to_string(), NO_GIT, "{}", root.display());
        };
        let trees = &place.roots[0];
        // A repository above the given directory is none of a session.
        git(&place.top, &["init", "-q"]);
        fs::create_dir(trees.join("plain")).unwrap();
        refused(&trees.join("plain"));
        let two = trees.join("two");
        fs::create_dir(&two).unwrap();
        let private = place.top.join("source/.git");
        for text in [
            format!("gitdir: {}\n", private.display()),
            format!("gitdir: {}/worktrees/n-one\n", private.display()),
            "gitdir: own\n".to_owned(),
            "nonsense".to_owned(),
        ] {
            fs::write(two.join(".git"), text).unwrap();
            refused(&two);
        }
        // Its own directory cannot borrow another repository either.
        fs::create_dir(two.join("own")).unwrap();
        fs::write(two.join("own/gitdir"), two.join(".git").to_str().unwrap()).unwrap();
        fs::write(two.join("own/commondir"), private.to_str().unwrap()).unwrap();
        fs::write(two.join(".git"), "gitdir: own\n").unwrap();
        refused(&two);
        fs::remove_file(two.join(".git")).unwrap();
        symlink(&private, two.join(".git")).unwrap();
        refused(&two);
    }

    #[test]
    fn before_the_first_commit_everything_is_new() {
        let place = place("--object-format=sha1");
        let root = place.roots[0].join("three");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q"]);
        write(&root, &[("a.txt", "a\n"), ("b.txt", "b\n")]);
        git(&root, &["add", "a.txt"]);
        let list = changes(&root, &place.roots, true).unwrap();
        assert_eq!(list["base"], false);
        let entries = list["entries"].as_array().unwrap();
        assert_eq!(
            (&entries[0]["status"], &entries[1]["status"]),
            (&json!("added"), &json!("untracked"))
        );
    }

    #[test]
    fn history_keeps_commits_with_non_utf8_messages() {
        use crate::history::{commit, log};
        let p = place("--object-format=sha1");
        // A normal Git commit may recode the message. Write the exact bytes
        // without an encoding header, as found in older repositories.
        let output = |args: &[&str]| {
            let out = Command::new("git")
                .current_dir(&p.root)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        let parent = output(&["rev-parse", "HEAD"]);
        let tree = output(&["rev-parse", "HEAD^{tree}"]);
        let who = "Test <test@example.invalid> 1700000000 +0000";
        let mut raw =
            format!("tree {tree}\nparent {parent}\nauthor {who}\ncommitter {who}\n\n").into_bytes();
        raw.extend_from_slice(b"before \xff after\n\nbody \xfe\n");
        fs::write(p.root.join("raw"), raw).unwrap();
        let id = output(&["hash-object", "-t", "commit", "-w", "raw"]);
        git(&p.root, &["update-ref", "HEAD", &id]);
        git(&p.root, &["commit", "--allow-empty", "-m", "latest"]);

        let page = log(&p.root, &p.roots, None).unwrap();
        let rows = page["commits"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["subject"], "latest");
        assert_eq!(rows[1]["oid"], id);
        assert_eq!(rows[1]["subject"], "before \u{fffd} after");
        assert_eq!(rows[2]["oid"], parent);
        let detail = commit(&p.root, &p.roots, &id).unwrap();
        assert_eq!(
            detail["message"].as_str().unwrap().trim_end(),
            "before \u{fffd} after\n\nbody \u{fffd}"
        );
        assert_eq!(
            log(&p.root, &p.roots, Some(&id)).unwrap()["commits"][0]["oid"],
            parent
        );
    }

    #[test]
    fn history_stays_in_this_checkout() {
        use crate::history::{commit, log, patch};
        for format in ["--object-format=sha1", "--object-format=sha256"] {
            let p = place(format);
            let root = &p.root;
            let roots = &p.roots;
            let first = log(root, roots, None).unwrap();
            let page =
                crate::history::snapshot(root, roots, None, &[root.to_str().unwrap().to_owned()])
                    .unwrap();
            assert_eq!(page["worktrees"].as_array().unwrap().len(), 1);
            assert_eq!(page["worktrees"][0]["branch"], "one");
            assert_eq!(first["branch"], "one");
            let id = first["head"].as_str().unwrap();
            let row = commit(root, roots, id).unwrap();
            assert_eq!(row["files"].as_array().unwrap().len(), 5);
            assert!(
                patch(root, roots, id, "README.md").unwrap()["text"]
                    .as_str()
                    .unwrap()
                    .contains("+two")
            );
            for name in ["local.key", ".hidden/file", "src", "../README.md", ""] {
                assert!(patch(root, roots, id, name).is_err(), "{name}");
            }
            git(root, &["commit", "--allow-empty", "-m", "next"]);
            let page = log(root, roots, None).unwrap();
            let next = page["head"].as_str().unwrap();
            assert_eq!(
                log(root, roots, Some(next)).unwrap()["commits"][0]["oid"],
                id
            );
            git(root, &["reset", "--hard", id]);
            for other in [next, "--all", "HEAD", "HEAD~1"] {
                assert!(commit(root, roots, other).is_err());
                assert!(log(root, roots, Some(other)).is_err());
            }
        }
    }
}
