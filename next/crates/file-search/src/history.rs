//! Only the ancestry of this checkout. Never accept a revision expression,
//! an arbitrary object in the shared store or a directory as a patch path.
use crate::{
    changes::visible,
    git::{NO_GIT, Repository},
    place::{ABSENT, CLOSED, plain, secret},
};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const LARGE: &str = "the file is too large";
const PAGE: usize = 64;
const LIST: usize = 4 * 1024 * 1024;

fn complete(git: &Repository, args: &[&str], bytes: usize) -> Result<Vec<u8>> {
    let out = git.run(args, b"", bytes)?;
    ensure!(!out.cut, LARGE);
    Ok(out.data)
}

fn position(git: &Repository, head: &str, oid: &str) -> Result<usize> {
    ensure!(
        oid.len() == head.len() && oid.bytes().all(|b| b.is_ascii_hexdigit()),
        ABSENT
    );
    let ids = git.run(
        &["rev-list", "--topo-order", head, "--"],
        b"",
        8 * 1024 * 1024,
    )?;
    ids.data
        .split_inclusive(|b| *b == b'\n')
        .position(|line| line.strip_suffix(b"\n") == Some(oid.as_bytes()))
        .context(ABSENT)
}

pub fn log(root: &Path, roots: &[PathBuf], after: Option<&str>) -> Result<Value> {
    let git = Repository::of(root, roots)?;
    let head = git.commit("HEAD").context(NO_GIT)?;
    let skip = match after {
        Some(oid) => position(&git, &head, oid)? + 1,
        None => 0,
    };
    let data = complete(
        &git,
        &[
            "log",
            "--topo-order",
            "-z",
            "--no-show-signature",
            &format!("--skip={skip}"),
            &format!("--max-count={}", PAGE + 1),
            "--format=%H%x00%P%x00%an%x00%aI%x00%s",
            &head,
            "--",
        ],
        LIST,
    )?;
    // Git can emit legacy author and message bytes. Only display records
    // allow replacement characters. Path names below must stay exact.
    let data = String::from_utf8_lossy(&data);
    let fields: Vec<_> = data.split_terminator('\0').collect();
    ensure!(fields.len().is_multiple_of(5), NO_GIT);
    let rows: Vec<_> = fields
        .as_chunks::<5>()
        .0
        .iter()
        .take(PAGE)
        .map(|f| {
            json!({"oid":f[0],"parents":f[1].split_whitespace().collect::<Vec<_>>(),
               "author":f[2],"date":f[3],"subject":f[4]})
        })
        .collect();
    let mut page = json!({"commits":rows,"truncated":fields.len()>PAGE*5,"head":head});
    if let Some(branch) = git.branch()? {
        page["branch"] = branch.into();
    }
    Ok(page)
}

fn checked(root: &Path, roots: &[PathBuf], oid: &str) -> Result<Repository> {
    let git = Repository::of(root, roots)?;
    position(&git, &git.commit("HEAD").context(NO_GIT)?, oid)?;
    Ok(git)
}

// Compare merges with their first parent. Splitting renames into addition
// and deletion keeps the old side of a hidden file out of a visible patch.
fn comparison<'a>(git: &Repository, oid: &'a str) -> Result<Vec<&'a str>> {
    let parents = complete(git, &["show", "-s", "--format=%P", oid, "--"], 8192)?;
    let mut args = vec![
        "diff-tree",
        "-r",
        "--root",
        "--no-commit-id",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--relative",
        "--ignore-submodules=all",
    ];
    if !std::str::from_utf8(&parents)?.trim().is_empty() {
        args.push("--first-parent");
        args.push("--diff-merges=first-parent");
    }
    args.push(oid);
    Ok(args)
}

fn paths(git: &Repository, root: &Path, oid: &str, path: &str) -> Result<Vec<Value>> {
    let mut args = comparison(git, oid)?;
    args.extend(["--name-status", "-z", "--", path]);
    let names = complete(git, &args, LIST)?;
    let names = std::str::from_utf8(&names)?;
    let fields: Vec<_> = names.split_terminator('\0').collect();
    ensure!(fields.len().is_multiple_of(2), ABSENT);
    let pairs = fields.as_chunks::<2>().0.iter();
    ensure!(pairs.len() <= 5000, LARGE);
    if path != "." {
        ensure!(pairs.len() == 1 && fields[1] == path, ABSENT);
    }
    let seen = visible(git, root, pairs.clone().map(|p| p[1]))?;
    Ok(pairs
        .filter(|p| seen.contains(p[1]) && !secret(p[1]))
        .map(|p| {
            let status = match p[0] {
                "A" => "added",
                "D" => "deleted",
                _ => "modified",
            };
            json!({"status":status,"path":p[1]})
        })
        .collect())
}

pub fn commit(root: &Path, roots: &[PathBuf], oid: &str) -> Result<Value> {
    let git = checked(root, roots, oid)?;
    let data = complete(
        &git,
        &[
            "show",
            "-s",
            "--no-show-signature",
            "--format=%P%x00%an%x00%ae%x00%aI%x00%B",
            oid,
            "--",
        ],
        256 * 1024,
    )?;
    let data = String::from_utf8_lossy(&data);
    let mut fields = data.splitn(5, '\0');
    let parents: Vec<_> = fields.next().context(ABSENT)?.split_whitespace().collect();
    let author = fields.next().context(ABSENT)?;
    let email = fields.next().context(ABSENT)?;
    let date = fields.next().context(ABSENT)?;
    let message = fields.next().context(ABSENT)?;
    let mut files = paths(&git, root, oid, ".")?;
    let truncated = files.len() > 500;
    files.truncate(500);
    Ok(
        json!({"oid":oid,"parents":parents,"author":author,"email":email,"date":date,
        "message":message,"files":files,"truncated":truncated}),
    )
}

pub fn patch(root: &Path, roots: &[PathBuf], oid: &str, path: &str) -> Result<Value> {
    ensure!(plain(path) && !path.is_empty(), ABSENT);
    ensure!(!secret(path), CLOSED);
    let git = checked(root, roots, oid)?;
    ensure!(!paths(&git, root, oid, path)?.is_empty(), ABSENT);
    let mut args = comparison(&git, oid)?;
    args.extend(["-p", "--", path]);
    let out = git.run(&args, b"", 256 * 1024)?;
    let text = String::from_utf8_lossy(&out.data);
    Ok(json!({"mark":oid,"text":text,"limited":out.cut}))
}

/// Git knows other worktrees, including ones outside the service. Only
/// return rows whose exact directory the service admits for this person.
pub fn snapshot(
    root: &Path,
    roots: &[PathBuf],
    after: Option<&str>,
    worktrees: &[String],
) -> Result<Value> {
    let mut page = log(root, roots, after)?;
    if !worktrees.is_empty() {
        let git = Repository::of(root, roots)?;
        let data = git.worktrees()?;
        let mut rows = Vec::new();
        for record in data.split("\0\0") {
            let mut fields = record.split('\0');
            let Some(path) = fields.next().and_then(|s| s.strip_prefix("worktree ")) else {
                continue;
            };
            if !worktrees.iter().any(|allowed| allowed == path) {
                continue;
            }
            let Some(head) = fields.next().and_then(|s| s.strip_prefix("HEAD ")) else {
                continue;
            };
            if !matches!(head.len(), 40 | 64) || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let mut row = json!({"path":path,"head":head});
            match fields.next() {
                Some("detached") => {}
                Some(name) if name.starts_with("branch refs/heads/") => {
                    row["branch"] = name.trim_start_matches("branch refs/heads/").into();
                }
                _ => continue,
            }
            rows.push(row);
        }
        page["worktrees"] = rows.into();
    }
    Ok(page)
}
