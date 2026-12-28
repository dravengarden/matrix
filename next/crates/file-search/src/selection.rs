//! Capture exactly the file selected in the reader. Build only its parent
//! trees, preserving the rest of HEAD. No refs, checkout, staging or hooks.
use crate::{git::Repository, place, view};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    io::Read as _,
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};
const LIMIT: usize = 2 * 1024 * 1024;

fn current(root: &Path, path: &str) -> Result<(Vec<u8>, bool)> {
    let file = place::open(root, path)?;
    let before = view::mark(&file)?;
    let mut data = Vec::new();
    (&file).take(LIMIT as u64 + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() <= LIMIT
            && !data.contains(&0)
            && std::str::from_utf8(&data).is_ok()
            && view::mark(&file)? == before,
        "unavailable selection"
    );
    Ok((data, file.metadata()?.permissions().mode() & 0o111 != 0))
}

pub fn blob(root: &Path, roots: &[PathBuf], path: &str) -> Result<Value> {
    let git = Repository::of(root, roots)?;
    let (data, _) = current(root, path)?;
    let hash = git.run(&["hash-object", "--stdin"], &data, 128)?;
    Ok(json!({"path":path,"oid":std::str::from_utf8(&hash.data)?.trim()}))
}

pub fn capture(
    root: &Path,
    roots: &[PathBuf],
    source: &str,
    path: &str,
    base: Option<&str>,
) -> Result<Value> {
    let git = Repository::of(root, roots)?;
    git.staging(Path::new(source))?;
    let head = git.head()?;
    ensure!(
        base.is_none_or(|b| b.eq_ignore_ascii_case(&head)),
        "selection base moved"
    );
    let (data, exec) = current(root, path)?;
    let parts: Vec<_> = path.split('/').collect();
    ensure!(parts.len() <= 24, "selection path too deep");
    let mut parents = Vec::new();
    let mut at = Some(head.clone());
    let mut left = 4 * 1024 * 1024;
    for (i, part) in parts.iter().enumerate() {
        let mut kept = Vec::new();
        let mut next = None;
        if let Some(tree) = at {
            let listing = git.run(&["ls-tree", "-z", &tree], b"", left)?;
            ensure!(!listing.cut, "selection tree too large");
            left -= listing.data.len();
            for line in listing.data.split_inclusive(|b| *b == 0) {
                let tab = line
                    .iter()
                    .position(|b| *b == b'\t')
                    .ok_or_else(|| anyhow::anyhow!("invalid tree"))?;
                if line[tab + 1..line.len() - 1] == *part.as_bytes() {
                    let meta = std::str::from_utf8(&line[..tab])?;
                    if i + 1 < parts.len() {
                        next = Some(
                            meta.strip_prefix("040000 tree ")
                                .ok_or_else(|| anyhow::anyhow!("not a tree"))?
                                .to_owned(),
                        );
                    } else {
                        ensure!(
                            meta.starts_with("100644 blob ") || meta.starts_with("100755 blob "),
                            "not a file"
                        );
                    }
                } else {
                    kept.extend_from_slice(line);
                }
            }
        }
        parents.push((part, kept));
        at = next;
    }
    let blob = git.stage(&["hash-object", "-w", "--stdin"], &data)?;
    let mut oid = blob.clone();
    let mut mode = if exec { "100755 blob" } else { "100644 blob" };
    for (name, mut entries) in parents.into_iter().rev() {
        entries.extend(format!("{mode} {oid}\t{name}\0").as_bytes());
        oid = git.stage(&["mktree", "-z"], &entries)?;
        mode = "040000 tree";
    }
    let commit = git.stage(&["commit-tree", &oid, "-p", &head], b"Review selection\n")?;
    ensure!(
        git.head()? == head && current(root, path)? == (data, exec),
        "selection moved"
    );
    git.publish()?;
    Ok(json!({"base":head,"commit":commit,"blob":blob,"path":path}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink, process::Command};
    fn git(at: &Path, args: &[&str]) -> String {
        let r = Command::new("git")
            .current_dir(at)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(r.status.success(), "{:?}", r.stderr);
        String::from_utf8(r.stdout).unwrap().trim().into()
    }
    #[test]
    fn selected_blob_only_and_no_checkout_change() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path().canonicalize()?;
        let repo = home.join("src");
        let tree = home.join("read");
        fs::create_dir(&repo)?;
        git(&repo, &["init", "-q"]);
        fs::create_dir(repo.join("lib"))?;
        fs::write(repo.join("lib/a"), "before")?;
        fs::write(repo.join("b"), "base")?;
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "base"]);
        git(
            &repo,
            &["worktree", "add", "--detach", tree.to_str().unwrap()],
        );
        fs::write(tree.join("lib/a"), "stage")?;
        git(&tree, &["add", "lib/a"]);
        fs::write(tree.join("lib/a"), "selected")?;
        fs::write(tree.join("b"), "other")?;
        fs::write(tree.join("secret.txt"), "private")?;
        fs::write(tree.join(".gitignore"), "ignored")?;
        fs::write(tree.join("ignored"), "no")?;
        symlink("b", tree.join("link"))?;
        let head = git(&tree, &["rev-parse", "HEAD"]);
        let refs = git(&tree, &["show-ref"]);
        let index = fs::read(git(&tree, &["rev-parse", "--git-path", "index"]))?;
        let roots = &[home];
        let take = |path| capture(&tree, roots, repo.to_str().unwrap(), path, Some(&head));
        let out = take("lib/a")?;
        assert_eq!(out, take("lib/a")?);
        let id = out["commit"].as_str().unwrap();
        assert_eq!(git(&repo, &["show", &format!("{id}:lib/a")]), "selected");
        assert_eq!(git(&repo, &["show", &format!("{id}:b")]), "base");
        assert_eq!(out["blob"], blob(&tree, roots, "lib/a")?["oid"]);
        assert_eq!(git(&tree, &["show-ref"]), refs);
        assert_eq!(git(&tree, &["rev-parse", "HEAD"]), head);
        assert_eq!(
            fs::read(git(&tree, &["rev-parse", "--git-path", "index"]))?,
            index
        );
        assert_eq!(fs::read(tree.join("lib/a"))?, b"selected");
        for file in ["secret.txt", "ignored", "link", "../b", ".git", "lib"] {
            assert!(take(file).is_err(), "{file}");
        }
        assert!(
            capture(
                &tree,
                roots,
                repo.to_str().unwrap(),
                "b",
                Some(&"0".repeat(40))
            )
            .is_err()
        );
        assert!(capture(&tree, roots, "/wrong", "b", None).is_err());
        Ok(())
    }

    fn rv_tree() -> Result<(tempfile::TempDir, PathBuf, PathBuf, PathBuf)> {
        let dir = tempfile::tempdir()?;
        let home = dir.path().canonicalize()?;
        let (repo, tree) = (home.join("src"), home.join("read"));
        fs::create_dir(&repo)?;
        git(&repo, &["init", "-q"]);
        fs::create_dir_all(repo.join("d/e"))?;
        for (f, t) in [
            ("d/e/a", "one"),
            ("b", "base"),
            (".env", "KEY=1"),
            ("prod.key", "K"),
            ("kept.log", "tracked-but-ignored"),
            ("secrets.json", "{}"),
        ] {
            fs::write(repo.join(f), t)?;
        }
        fs::write(repo.join(".gitignore"), "*.log\n")?;
        git(&repo, &["add", "-f", "."]);
        git(&repo, &["commit", "-qm", "base"]);
        git(
            &repo,
            &["worktree", "add", "-b", "work", tree.to_str().unwrap()],
        );
        Ok((dir, home, repo, tree))
    }
    #[test]
    fn next_snapshot_cleans_only_interrupted_publications() -> Result<()> {
        if let Some(dir) = std::env::var_os("SNAPSHOT_TEST_EXIT_AT") {
            let home = PathBuf::from(dir);
            capture(
                &home.join("read"),
                std::slice::from_ref(&home),
                home.join("src").to_str().unwrap(),
                "b",
                None,
            )?;
            anyhow::bail!("publication did not stop");
        }
        let (_d, home, repo, tree) = rv_tree()?;
        let objects = repo.join(".git/objects");
        let status = Command::new(std::env::current_exe()?)
            .args(["--exact", std::thread::current().name().unwrap()])
            .env("SNAPSHOT_TEST_EXIT_AT", &home)
            .status()?;
        assert_eq!(status.code(), Some(75));
        let stale = fs::read_dir(&objects)?
            .filter_map(Result::ok)
            .find(|e| {
                e.file_name()
                    .as_encoded_bytes()
                    .starts_with(b"tmp_obj_matrix_")
            })
            .unwrap()
            .path();
        assert!(stale.metadata()?.len() > 0);
        let foreign = objects.join("tmp_obj_git");

        fs::write(&foreign, b"active git operation")?;
        let link = objects.join("tmp_obj_matrix_0123456789abcdeg");
        symlink(&foreign, &link)?;
        fs::write(tree.join("b"), "selected")?;
        capture(&tree, &[home], repo.to_str().unwrap(), "b", None)?;
        assert!(!stale.exists());
        assert_eq!(fs::read(&foreign)?, b"active git operation");
        assert!(link.is_symlink());
        Ok(())
    }
    #[test]
    fn rv_names_and_leaks() -> Result<()> {
        let (_d, home, repo, tree) = rv_tree()?;
        let roots = std::slice::from_ref(&home);
        let src = repo.to_str().unwrap();
        for (f, t) in [
            ("new file.rs", "fn n(){}"),
            ("d/new/deep.rs", "x"),
            ("tab\u{e9}\"q.rs", "quoted"),
            ("x.log", "ignored"),
            (".env.local", "s"),
            ("d/.env", "s"),
            ("id_rsa", "s"),
            ("my-secret.yaml", "s"),
            ("token.txt", "tok"),
            (".npmrc", "tok"),
            ("cert.pem", "p"),
        ] {
            fs::create_dir_all(tree.join(f).parent().unwrap())?;
            fs::write(tree.join(f), t)?;
        }
        fs::write(tree.join("exec.sh"), "#!")?;
        fs::set_permissions(tree.join("exec.sh"), fs::Permissions::from_mode(0o755))?;
        fs::hard_link(tree.join("id_rsa"), tree.join("hard"))?;
        symlink("/etc", tree.join("etc"))?;
        symlink(tree.join("id_rsa"), tree.join("ln"))?;
        fs::write(tree.join("prod.key"), "NEW")?;
        fs::write(tree.join("kept.log"), "changed")?;
        for f in [
            "new file.rs",
            "d/new/deep.rs",
            "tab\u{e9}\"q.rs",
            "x.log",
            ".env",
            ".env.local",
            "d/.env",
            "id_rsa",
            "hard",
            "ln",
            "etc/hostname",
            "prod.key",
            "my-secret.yaml",
            "secrets.json",
            "token.txt",
            ".npmrc",
            "cert.pem",
            "kept.log",
            "exec.sh",
            ".git/config",
            "a\nb",
            "/etc/hostname",
            "d",
            "",
            ".",
            "d/../b",
            "./b",
            "d//e/a",
            "D/e/a",
        ] {
            let r = capture(&tree, roots, src, f, None);
            if f == "token.txt" {
                assert_eq!(r.is_err(), crate::place::secret(f));
            } else {
                assert_eq!(
                    r.is_ok(),
                    matches!(
                        f,
                        "new file.rs" | "d/new/deep.rs" | "tab\u{e9}\"q.rs" | "exec.sh"
                    ),
                    "{f:?} {r:?}"
                );
            }
            println!(
                "RV {f:?} -> {}",
                match &r {
                    Ok(v) => {
                        let c = v["commit"].as_str().unwrap();
                        git(
                            &repo,
                            &[
                                "-c",
                                "core.quotePath=false",
                                "diff-tree",
                                "-r",
                                "--name-status",
                                "HEAD",
                                c,
                            ],
                        )
                    }
                    Err(e) => format!("refused {e}"),
                }
            );
        }
        git(&repo, &["fsck", "--strict", "--no-dangling"]);
        let odd: Vec<_> = walk(&repo.join(".git/objects"))?
            .into_iter()
            .filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with('.'))
            .collect();
        assert!(odd.is_empty(), "{odd:?}");
        Ok(())
    }
    fn walk(p: &Path) -> Result<Vec<PathBuf>> {
        let mut out = vec![];
        for e in fs::read_dir(p)? {
            let e = e?.path();
            if e.is_dir() {
                out.extend(walk(&e)?)
            } else {
                out.push(e)
            }
        }
        Ok(out)
    }
    #[test]
    fn rv_checkout_index_refs_untouched_and_gc() -> Result<()> {
        let (_d, home, repo, tree) = rv_tree()?;
        let roots = std::slice::from_ref(&home);
        let src = repo.to_str().unwrap();
        fs::write(tree.join("b"), "staged")?;
        git(&tree, &["add", "b"]);
        fs::write(tree.join("b"), "work\r\n")?;
        let state = || -> Result<String> {
            Ok(format!(
                "{} {} {} {:?} {}",
                git(&repo, &["for-each-ref"]),
                git(&tree, &["status", "--porcelain=v2", "--branch"]),
                git(&tree, &["reflog", "--all"]),
                fs::read(repo.join(".git/worktrees/read/index"))?.len(),
                git(&repo, &["stash", "list"])
            ))
        };
        let before = state()?;
        let hook = repo.join(".git/hooks/reference-transaction");
        fs::write(&hook, format!("#!/bin/sh\ntouch {}/ran\n", home.display()))?;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
        git(
            &repo,
            &[
                "config",
                "filter.x.clean",
                &format!("touch {}/ran; cat", home.display()),
            ],
        );
        git(&repo, &["config", "core.autocrlf", "true"]);
        fs::write(repo.join(".git/info/attributes"), "* filter=x\n")?;
        let v = capture(&tree, roots, src, "b", None)?;
        assert!(
            !home.join("ran").exists(),
            "a program of the repository ran"
        );
        fs::remove_file(&hook)?;
        fs::remove_file(repo.join(".git/info/attributes"))?;
        git(&repo, &["config", "core.autocrlf", "false"]);
        assert_eq!(before, state()?);
        let c = v["commit"].as_str().unwrap();
        assert_eq!(
            Command::new("git")
                .current_dir(&repo)
                .args(["cat-file", "blob", &format!("{c}:b")])
                .output()?
                .stdout,
            b"work\r\n"
        );
        println!(
            "RV author {}",
            git(&repo, &["show", "-s", "--format=%an %ae %s %P", c])
        );
        assert!(git(&repo, &["for-each-ref", "--contains", c]).is_empty());
        println!("RV clone gets it: {}", {
            let o = home.join("clone");
            git(
                &home,
                &["clone", "-q", "--no-local", src, o.to_str().unwrap()],
            );
            Command::new("git")
                .current_dir(&o)
                .args(["cat-file", "-e", c])
                .status()?
                .success()
        });
        git(&repo, &["gc", "-q"]);
        println!(
            "RV after gc present: {}",
            Command::new("git")
                .current_dir(&repo)
                .args(["cat-file", "-e", c])
                .status()?
                .success()
        );
        git(&repo, &["gc", "-q", "--prune=now"]);
        println!(
            "RV after gc --prune=now present: {}",
            Command::new("git")
                .current_dir(&repo)
                .args(["cat-file", "-e", c])
                .status()?
                .success()
        );
        assert!(capture(&tree, roots, src, "b", None).is_ok());
        // moved head
        git(&tree, &["commit", "-qam", "next"]);
        assert!(capture(&tree, roots, src, "b", v["base"].as_str()).is_err());
        // submodule and packed trees
        git(
            &tree,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{},sub", "1".repeat(40)),
            ],
        );
        git(&tree, &["commit", "-qm", "sub"]);
        fs::write(tree.join("d/e/a"), "two")?;
        println!(
            "RV with a submodule {:?}",
            capture(&tree, roots, src, "d/e/a", None).is_ok()
        );
        println!(
            "RV main checkout {:?}",
            capture(&repo, roots, src, "b", None).map_err(|e| e.to_string())
        );
        Ok(())
    }
    #[test]
    fn rv_race_with_writer() -> Result<()> {
        let (_d, home, repo, tree) = rv_tree()?;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (s2, t2) = (stop.clone(), tree.clone());
        let h = std::thread::spawn(move || {
            let mut i = 0u64;
            while !s2.load(std::sync::atomic::Ordering::Relaxed) {
                i += 1;
                let _ = fs::remove_file(t2.join("b"));
                if i % 2 == 0 {
                    let _ = symlink("id_rsa", t2.join("b"));
                    let _ = fs::remove_file(t2.join("b"));
                }
                let _ = fs::write(t2.join("b"), format!("v{i}"));
                std::thread::sleep(std::time::Duration::from_millis(i % 40));
            }
        });
        fs::write(tree.join("id_rsa"), "PRIVATE")?;
        let (mut ok, mut no) = (0, 0);
        for _ in 0..40 {
            match capture(
                &tree,
                std::slice::from_ref(&home),
                repo.to_str().unwrap(),
                "b",
                None,
            ) {
                Ok(v) => {
                    ok += 1;
                    let t = git(
                        &repo,
                        &["show", &format!("{}:b", v["commit"].as_str().unwrap())],
                    );
                    assert!(t.starts_with('v') || t.is_empty(), "{t}");
                }
                Err(_) => no += 1,
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        h.join().unwrap();
        println!("RV race ok {ok} refused {no}");
        Ok(())
    }
}
