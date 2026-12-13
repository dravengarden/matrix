//! Blocking Git plumbing. Only advance_verified writes a ref.
use super::{AtomicBundle, ChangeRecord, ChangeState};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// Input is a snapshot for one repo/branch. Bundle membership is all-or-none,
/// including when a held member is a dependency of an otherwise ready change.
pub fn select_batch(records: &[ChangeRecord], bundles: &[AtomicBundle]) -> Vec<ChangeRecord> {
    let mut ready: HashSet<_> = records
        .iter()
        .filter(|c| c.state == ChangeState::Integrated)
        .map(|c| c.change_id.as_str())
        .collect();
    let mut batch = Vec::new();
    loop {
        let before = batch.len();
        for c in records {
            if ready.contains(c.change_id.as_str()) {
                continue;
            }
            let unit = match bundles.iter().find(|b| b.change_ids.contains(&c.change_id)) {
                Some(b) => {
                    let Ok(ids) = super::validate_and_order_bundle(b, records) else {
                        continue;
                    };
                    ids.into_iter()
                        .map(|id| records.iter().find(|r| r.change_id == id).unwrap())
                        .collect()
                }
                None => vec![c],
            };
            if unit.iter().all(|r| {
                r.permitted()
                    && r.state == ChangeState::Queued
                    && r.depends_on.iter().all(|dep| {
                        ready.contains(dep.as_str())
                            || (unit.len() > 1 && unit.iter().any(|u| u.change_id == *dep))
                    })
            }) {
                for r in unit {
                    ready.insert(&r.change_id);
                    batch.push(r.clone());
                }
            }
        }
        if before == batch.len() {
            return batch;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ConflictReport {
    pub offending_change_id: String,
    pub conflicting_paths: Vec<PathBuf>,
}
impl std::fmt::Display for ConflictReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "merge conflict in {}: {:?}",
            self.offending_change_id, self.conflicting_paths
        )
    }
}
impl std::error::Error for ConflictReport {}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Candidate {
    pub(super) repo: String,
    pub(super) target_branch: String,
    pub(super) authority_epoch: u64,
    pub(super) base_oid: String,
    pub(super) tree_oid: String,
    pub(super) commit_oid: String,
    pub(super) changes: Vec<ChangeRecord>,
}

impl Candidate {
    pub fn commit_oid(&self) -> &str {
        &self.commit_oid
    }
    pub fn tree_oid(&self) -> &str {
        &self.tree_oid
    }
    pub fn base_oid(&self) -> &str {
        &self.base_oid
    }
    pub fn changes(&self) -> &[ChangeRecord] {
        &self.changes
    }
}

pub(super) fn full_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn git(dir: &Path, args: &[&str]) -> Result<Output> {
    Ok(Command::new("git")
        .arg("--git-dir")
        .arg(dir)
        .args(["--no-lazy-fetch", "--no-replace-objects"])
        .args(args)
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_NAMESPACE")
        .env("GIT_AUTHOR_NAME", "Matrix Integrator")
        .env("GIT_AUTHOR_EMAIL", "integrator@matrix.invalid")
        .env("GIT_COMMITTER_NAME", "Matrix Integrator")
        .env("GIT_COMMITTER_EMAIL", "integrator@matrix.invalid")
        .output()?)
}

fn success(out: Output) -> Result<String> {
    ensure!(
        out.status.success(),
        "Git failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

pub struct Integrator<'a> {
    pub git_dir: &'a Path,
    pub repo: &'a str,
    pub target_branch: &'a str,
    pub authority_epoch: u64,
}

impl Integrator<'_> {
    pub fn build_candidate(&self, changes: &[ChangeRecord]) -> Result<Candidate> {
        ensure!(!changes.is_empty(), "empty candidate");
        let dir = self.git_dir;
        ensure!(
            success(git(dir, &["rev-parse", "--is-bare-repository"])?)? == "true",
            "expected a bare repository"
        );
        let branch = format!("refs/heads/{}", self.target_branch);
        success(git(dir, &["check-ref-format", &branch])?)?;
        let base_oid = success(git(dir, &["show-ref", "--verify", "--hash", &branch])?)?;
        let mut commit_oid = base_oid.clone();
        let mut tree_oid = String::new();
        let mut seen = HashSet::new();
        for c in changes {
            ensure!(
                c.repo == self.repo
                    && c.target_branch == self.target_branch
                    && c.permitted()
                    && c.state == ChangeState::Queued
                    && seen.insert(&c.change_id),
                "ineligible change {}",
                c.change_id
            );
            let oid = &c.revision_oid;
            ensure!(
                full_oid(oid)
                    && oid.len() == base_oid.len()
                    && success(git(dir, &["cat-file", "-t", oid])?)? == "commit",
                "invalid revision"
            );
            let merge = git(
                dir,
                &[
                    "merge-tree",
                    "--write-tree",
                    "--name-only",
                    "-z",
                    &commit_oid,
                    oid,
                ],
            )?;
            if merge.status.code() == Some(1) {
                use std::os::unix::ffi::OsStrExt;
                let conflicting_paths = merge
                    .stdout
                    .split(|b| *b == 0)
                    .skip(1)
                    .take_while(|path| !path.is_empty())
                    .map(|path| PathBuf::from(std::ffi::OsStr::from_bytes(path)))
                    .collect();
                return Err(ConflictReport {
                    offending_change_id: c.change_id.clone(),
                    conflicting_paths,
                }
                .into());
            }
            tree_oid = success(merge)?.trim_end_matches('\0').to_owned();
            ensure!(full_oid(&tree_oid), "unexpected merge-tree result");
            commit_oid = success(git(
                dir,
                &[
                    "commit-tree",
                    &tree_oid,
                    "-p",
                    &commit_oid,
                    "-p",
                    oid,
                    "-m",
                    &format!("Integrate {} revision {}", c.change_id, c.current_revision),
                ],
            )?)?;
        }
        Ok(Candidate {
            repo: self.repo.into(),
            target_branch: self.target_branch.into(),
            authority_epoch: self.authority_epoch,
            base_oid,
            tree_oid,
            commit_oid,
            changes: changes.to_vec(),
        })
    }

    pub(super) fn advance_verified(&self, candidate: &Candidate) -> Result<()> {
        ensure!(
            candidate.repo == self.repo
                && candidate.target_branch == self.target_branch
                && candidate.authority_epoch == self.authority_epoch,
            "candidate authority mismatch"
        );
        let branch = format!("refs/heads/{}", self.target_branch);
        success(git(
            self.git_dir,
            &[
                "update-ref",
                "--no-deref",
                &branch,
                &candidate.commit_oid,
                &candidate.base_oid,
            ],
        )?)
        .context("candidate compare-and-swap failed")?;
        Ok(())
    }
}

pub const MAX_DIAGNOSTIC_RUNS: usize = 3;

/// Given a failed full batch and a passing base, replay prefix outcomes
/// (true = passed). Return the next prefix length or the suspected index.
/// A non-monotonic/interaction failure requires independent confirmation.
#[derive(Debug, PartialEq, Eq)]
pub enum BisectPlan {
    TestPrefix(usize),
    Suspect(usize),
    Escalate,
}

pub fn plan_bisect_splits(len: usize, passed: &[bool]) -> BisectPlan {
    let (mut lo, mut hi) = (0, len);
    for &pass in passed.iter().take(MAX_DIAGNOSTIC_RUNS) {
        if hi - lo <= 1 {
            break;
        }
        let mid = lo + (hi - lo) / 2;
        if pass {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    if hi - lo == 1 {
        BisectPlan::Suspect(lo)
    } else if len == 0 || passed.len() >= MAX_DIAGNOSTIC_RUNS {
        BisectPlan::Escalate
    } else {
        BisectPlan::TestPrefix(lo + (hi - lo) / 2)
    }
}
