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
}
