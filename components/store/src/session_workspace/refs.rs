use std::path::Path;

use anyhow::{Context as _, Result, bail};

use super::{
    CANONICAL_SESSION_BASE_REF_PREFIX, CANONICAL_SESSION_BRANCH_PREFIX,
    LEGACY_SESSION_BASE_REF_PREFIX, LEGACY_SESSION_BRANCH_PREFIX, git_output, git_ref_exists,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ResolvedSessionBranch {
    pub branch: String,
    pub branch_ref: String,
    pub existed: bool,
}

#[derive(Debug)]
pub(super) enum DualBranchError {
    Conflict(String),
    Io(anyhow::Error),
}

impl From<DualBranchError> for anyhow::Error {
    fn from(error: DualBranchError) -> Self {
        match error {
            DualBranchError::Conflict(message) => anyhow::anyhow!(message),
            DualBranchError::Io(error) => error,
        }
    }
}

pub fn canonical_session_branch(session_id: &str) -> String {
    format!("{CANONICAL_SESSION_BRANCH_PREFIX}{session_id}")
}

pub fn legacy_session_branch(session_id: &str) -> String {
    format!("{LEGACY_SESSION_BRANCH_PREFIX}{session_id}")
}

pub fn canonical_session_branch_ref(session_id: &str) -> String {
    format!("refs/heads/{CANONICAL_SESSION_BRANCH_PREFIX}{session_id}")
}

pub fn legacy_session_branch_ref(session_id: &str) -> String {
    format!("refs/heads/{LEGACY_SESSION_BRANCH_PREFIX}{session_id}")
}

pub fn canonical_session_base_ref(session_id: &str) -> String {
    format!("{CANONICAL_SESSION_BASE_REF_PREFIX}{session_id}")
}

pub fn legacy_session_base_ref(session_id: &str) -> String {
    format!("{LEGACY_SESSION_BASE_REF_PREFIX}{session_id}")
}

pub fn is_session_branch_for(branch: &str, session_id: &str) -> bool {
    branch
        .strip_prefix(CANONICAL_SESSION_BRANCH_PREFIX)
        .or_else(|| branch.strip_prefix(LEGACY_SESSION_BRANCH_PREFIX))
        == Some(session_id)
}

pub fn is_session_branch_ref_for(reference: &str, session_id: &str) -> bool {
    reference
        .strip_prefix("refs/heads/")
        .is_some_and(|branch| is_session_branch_for(branch, session_id))
}

pub(super) async fn any_session_branch_exists(repository: &Path, session_id: &str) -> Result<bool> {
    let canonical = canonical_session_branch_ref(session_id);
    let legacy = legacy_session_branch_ref(session_id);
    Ok(
        git_ref_exists(repository, &canonical).await?
            || git_ref_exists(repository, &legacy).await?,
    )
}

pub(super) async fn ensure_no_conflicting_dual_branch(
    repository: &Path,
    session_id: &str,
) -> std::result::Result<(), DualBranchError> {
    let canonical_ref = canonical_session_branch_ref(session_id);
    let legacy_ref = legacy_session_branch_ref(session_id);
    if !git_ref_exists(repository, &canonical_ref)
        .await
        .map_err(DualBranchError::Io)?
        || !git_ref_exists(repository, &legacy_ref)
            .await
            .map_err(DualBranchError::Io)?
    {
        return Ok(());
    }
    let canonical_oid = git_output(
        repository,
        ["rev-parse", &format!("{canonical_ref}^{{commit}}")],
    )
    .await
    .context("resolving canonical session branch")
    .map_err(DualBranchError::Io)?;
    let legacy_oid = git_output(
        repository,
        ["rev-parse", &format!("{legacy_ref}^{{commit}}")],
    )
    .await
    .context("resolving legacy session branch")
    .map_err(DualBranchError::Io)?;
    if canonical_oid != legacy_oid {
        return Err(DualBranchError::Conflict(format!(
            "ambiguous conflicting dual session branches exist for {session_id}: {canonical_ref} ({canonical_oid}) vs {legacy_ref} ({legacy_oid})"
        )));
    }
    Ok(())
}

/// Resolve the task branch for `session_id` without moving or renaming
/// existing refs:
/// - New sessions create `matrix/<id>`.
/// - An existing canonical branch is reused.
/// - An existing legacy branch is reused in place when canonical is absent.
/// - When both exist at the same commit, canonical takes precedence.
/// - When both exist at different commits, fail closed.
pub(super) async fn resolve_session_branch(
    repository: &Path,
    session_id: &str,
) -> std::result::Result<ResolvedSessionBranch, DualBranchError> {
    let canonical_branch = canonical_session_branch(session_id);
    let canonical_ref = canonical_session_branch_ref(session_id);
    let legacy_branch = legacy_session_branch(session_id);
    let legacy_ref = legacy_session_branch_ref(session_id);
    let has_canonical = git_ref_exists(repository, &canonical_ref)
        .await
        .map_err(DualBranchError::Io)?;
    let has_legacy = git_ref_exists(repository, &legacy_ref)
        .await
        .map_err(DualBranchError::Io)?;
    match (has_canonical, has_legacy) {
        (true, true) => {
            ensure_no_conflicting_dual_branch(repository, session_id).await?;
            Ok(ResolvedSessionBranch {
                branch: canonical_branch,
                branch_ref: canonical_ref,
                existed: true,
            })
        }
        (true, false) => Ok(ResolvedSessionBranch {
            branch: canonical_branch,
            branch_ref: canonical_ref,
            existed: true,
        }),
        (false, true) => Ok(ResolvedSessionBranch {
            branch: legacy_branch,
            branch_ref: legacy_ref,
            existed: true,
        }),
        (false, false) => Ok(ResolvedSessionBranch {
            branch: canonical_branch,
            branch_ref: canonical_ref,
            existed: false,
        }),
    }
}

pub(super) async fn attach_detached_session_branch(
    repository: &Path,
    checkout: &Path,
    session_id: &str,
) -> Result<()> {
    let resolved = resolve_session_branch(repository, session_id).await?;
    if resolved.existed {
        let detached_revision = git_output(checkout, ["rev-parse", "HEAD^{commit}"]).await?;
        let branch_revision = git_output(
            repository,
            ["rev-parse", &format!("{}^{{commit}}", resolved.branch_ref)],
        )
        .await?;
        if detached_revision != branch_revision {
            bail!(
                "legacy detached session {} diverges from existing task branch {}; preserving both",
                checkout.display(),
                resolved.branch
            );
        }
        git_output(checkout, ["switch", &resolved.branch])
            .await
            .context("attaching legacy session worktree to its existing task branch")?;
    } else {
        git_output(checkout, ["switch", "-c", &resolved.branch])
            .await
            .context("anchoring legacy detached session worktree on a task branch")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::session_workspace::colocated::prepare_from_base;
    use crate::session_workspace::{PrepareWorkspaceRequest, current_branch, prepare};

    async fn git(path: &Path, args: &[&str]) -> String {
        git_output(path, args).await.unwrap()
    }

    async fn init_repo_with_two_commits(root: &Path) -> (PathBuf, String, String) {
        let source = root.join("repo");
        git(root, &["init", "-b", "main", "repo"]).await;
        git(&source, &["config", "user.name", "Test"]).await;
        git(&source, &["config", "user.email", "test@example.invalid"]).await;
        std::fs::write(source.join("file.txt"), "first\n").unwrap();
        git(&source, &["add", "file.txt"]).await;
        git(&source, &["commit", "-m", "first"]).await;
        let first = git(&source, &["rev-parse", "HEAD"]).await;
        std::fs::write(source.join("file.txt"), "second\n").unwrap();
        git(&source, &["add", "file.txt"]).await;
        git(&source, &["commit", "-m", "second"]).await;
        let second = git(&source, &["rev-parse", "HEAD"]).await;
        let origin = root.join("origin.git");
        git(root, &["clone", "--bare", "repo", "origin.git"]).await;
        git(
            &source,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        )
        .await;
        (source, first, second)
    }

    #[tokio::test]
    async fn legacy_branch_resumes_in_place_and_dual_prefix_precedence_applies() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (source, first, second) = init_repo_with_two_commits(&root).await;
        let managed = root.join("managed");

        // 1. Existing legacy branch is reused without moving or renaming.
        let legacy_id = "sess-legacy-only";
        let legacy_name = legacy_session_branch(legacy_id);
        git(&source, &["branch", &legacy_name, &first]).await;
        let prepared = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: legacy_id.to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await
        .unwrap();
        assert_eq!(
            current_branch(Path::new(&prepared.path))
                .await
                .unwrap()
                .as_deref(),
            Some(legacy_name.as_str())
        );
        assert!(
            !git_ref_exists(&source, &canonical_session_branch_ref(legacy_id))
                .await
                .unwrap()
        );
        // Re-entering existing legacy worktree preserves it untouched.
        let resumed = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: legacy_id.to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await
        .unwrap();
        assert!(!resumed.created);
        assert_eq!(
            current_branch(Path::new(&resumed.path))
                .await
                .unwrap()
                .as_deref(),
            Some(legacy_name.as_str())
        );

        // 2. Detached legacy worktree attaches to existing legacy branch without renaming.
        let detached_id = "sess-detached-legacy";
        let detached_wt = managed.join(detached_id);
        git(
            &source,
            &["branch", &legacy_session_branch(detached_id), &first],
        )
        .await;
        git(
            &source,
            &[
                "worktree",
                "add",
                "--detach",
                detached_wt.to_str().unwrap(),
                &first,
            ],
        )
        .await;
        let attached = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: detached_id.to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await
        .unwrap();
        assert_eq!(
            current_branch(Path::new(&attached.path))
                .await
                .unwrap()
                .as_deref(),
            Some(legacy_session_branch(detached_id).as_str())
        );

        // 3. Same-commit dual refs prefer canonical without deleting legacy.
        let same_id = "sess-dual-same";
        let canonical_same = canonical_session_branch(same_id);
        let legacy_same = legacy_session_branch(same_id);
        git(&source, &["branch", &canonical_same, &first]).await;
        git(&source, &["branch", &legacy_same, &first]).await;
        let dual_same = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: same_id.to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await
        .unwrap();
        assert_eq!(
            current_branch(Path::new(&dual_same.path))
                .await
                .unwrap()
                .as_deref(),
            Some(canonical_same.as_str())
        );
        assert!(
            git_ref_exists(&source, &legacy_session_branch_ref(same_id))
                .await
                .unwrap()
        );

        // 4. Divergent dual refs fail closed on prepare.
        let conflict_id = "sess-dual-conflict";
        git(
            &source,
            &["branch", &canonical_session_branch(conflict_id), &first],
        )
        .await;
        git(
            &source,
            &["branch", &legacy_session_branch(conflict_id), &second],
        )
        .await;
        let error = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: conflict_id.to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("ambiguous conflicting dual"));

        // 5. prepare_from_base rejects when a legacy branch already exists.
        let base_err = prepare_from_base(&source, legacy_id, &managed, &second)
            .await
            .unwrap_err();
        assert!(
            base_err
                .to_string()
                .contains("explicit base requires a new session")
        );
    }
}
