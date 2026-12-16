//! Source reclamation is a separate, Controller-authorized final step of
//! terminal cleanup. Artifact continuations alone never authorize this step.
use super::*;
use anyhow::ensure;

pub(super) async fn common_dir(path: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(
        git_output(
            path,
            ["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await?,
    )
    .canonicalize()?)
}

#[derive(PartialEq, Eq)]
struct Registration {
    git_dir: PathBuf,
    branch_ref: String,
    incarnation: String,
}

pub struct ReclaimTarget {
    registration: Registration,
    source: Option<PathBuf>,
}

impl ReclaimTarget {
    pub fn incarnation(&self) -> &str {
        &self.registration.incarnation
    }
}

impl CleanupWorkspace {
    fn checkout(&self) -> Result<PathBuf> {
        self.verify()?;
        let path = self.worktree_root.join(&self.session_id);
        ensure!(
            path.canonicalize()? == path && path.join(".git").symlink_metadata()?.is_file(),
            "invalid linked worktree"
        );
        Ok(path)
    }

    /// Capture registration as well as the directory object. An absent
    /// marker is valid for ordinary Web preparation. A present marker must
    /// decode with the same closed schema as colocated preparation.
    fn registration(&self) -> Result<Registration> {
        let checkout = self.checkout()?;
        let git_dir = linked_dir(&checkout)?;
        let head = git_dir.join("HEAD");
        let meta = head.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= 8192,
            "foreign session branch"
        );
        let head_text = std::fs::read_to_string(head)?;
        let branch_ref = head_text
            .trim_end()
            .strip_prefix("ref: ")
            .filter(|reference| is_session_branch_ref_for(reference, &self.session_id))
            .context("foreign session branch")?
            .to_owned();
        let marker = git_dir.join("cowboy-colocated.json");
        let incarnation = match marker.symlink_metadata() {
            Ok(meta) => {
                ensure!(
                    meta.is_file() && meta.len() <= 8192,
                    "invalid worktree marker"
                );
                colocated::cleanup_incarnation(&std::fs::read(marker)?, &self.session_id)?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                crate::UNATTESTED_WEB_WORKTREE.to_owned()
            }
            Err(error) => return Err(error.into()),
        };
        Ok(Registration {
            git_dir,
            branch_ref,
            incarnation,
        })
    }

    pub fn observe_source(&self, source: Option<PathBuf>) -> Result<ReclaimTarget> {
        let registration = self.registration()?;
        ensure!(
            source.is_none() || registration.incarnation == crate::UNATTESTED_WEB_WORKTREE,
            "unexpected colocated marker for split checkout"
        );
        Ok(ReclaimTarget {
            registration,
            source,
        })
    }

    pub fn log_retention(&self, reason: &'static str) {
        tracing::warn!(session = %self.session_id, path = %self.worktree_root.join(&self.session_id).display(), reason, "retained deleted session worktree");
    }

    pub async fn verify_source(&self, target: &ReclaimTarget) -> Result<()> {
        let path = self.checkout()?;
        let common = common_dir(&path).await?;
        ensure!(
            target.registration.git_dir.parent() == Some(common.join("worktrees").as_path()),
            "not a registered linked checkout"
        );
        if let Some(source) = &target.source {
            ensure!(common_dir(source).await? == common, "foreign source");
        }
        refs::ensure_no_conflicting_dual_branch(&common, &self.session_id).await?;
        ensure!(
            self.registration()? == target.registration,
            "checkout changed"
        );
        Ok(())
    }

    pub async fn reclaim_source(&self, target: &ReclaimTarget) -> Option<&'static str> {
        let reason = match self.try_reclaim(target).await {
            Ok(None) => return None,
            Ok(Some(reason)) => reason,
            Err(_) => "check_failed",
        };
        self.log_retention(reason);
        Some(reason)
    }

    async fn try_reclaim(&self, target: &ReclaimTarget) -> Result<Option<&'static str>> {
        self.verify_source(target).await?;
        let _lock = acquire_session_lock(&self.worktree_root, &self.session_id).await?;
        let path = self.checkout()?;
        let common = common_dir(&path).await?;
        let branch = &target.registration.branch_ref;
        let head = revision(&path, branch).await?;
        if dirty(&path).await? {
            return Ok(Some("dirty"));
        }
        if !published(&path, &head, &self.session_id).await? {
            return Ok(Some("unpushed"));
        }
        // Network checks may take seconds. Recheck the checkout, publication
        // subject and index under the same preparation lock. Git's own
        // non-forced removal also refuses a newly dirty or locked worktree.
        ensure!(revision(&path, branch).await? == head, "HEAD changed");
        if dirty(&path).await? {
            return Ok(Some("dirty"));
        }
        self.verify_source(target).await?;
        git_output(
            &common,
            [
                OsStr::new("worktree"),
                OsStr::new("remove"),
                OsStr::new("--"),
                path.as_os_str(),
            ],
        )
        .await?;
        Ok(None)
    }
}

fn linked_dir(path: &Path) -> Result<PathBuf> {
    let file = path.join(".git");
    ensure!(file.symlink_metadata()?.len() <= 8192, "invalid gitfile");
    let text = std::fs::read_to_string(&file)?;
    let dir = PathBuf::from(
        text.trim_end()
            .strip_prefix("gitdir: ")
            .context("invalid gitdir")?,
    );
    let commondir = dir.join("commondir");
    let meta = commondir.symlink_metadata()?;
    ensure!(meta.is_file() && meta.len() <= 8192, "invalid commondir");
    let common = dir
        .join(std::fs::read_to_string(commondir)?.trim_end())
        .canonicalize()?;
    ensure!(
        dir.parent() == Some(common.join("worktrees").as_path()),
        "invalid linked checkout"
    );
    let back = dir.join("gitdir");
    let metadata = back.symlink_metadata()?;
    ensure!(
        dir.canonicalize()? == dir
            && metadata.is_file()
            && metadata.len() <= 8192
            && Path::new(std::fs::read_to_string(back)?.trim_end()) == file,
        "foreign worktree registration"
    );
    Ok(dir)
}

async fn revision(path: &Path, branch: &str) -> Result<String> {
    ensure!(
        git_output(path, ["symbolic-ref", "HEAD"]).await? == branch,
        "foreign branch"
    );
    git_output(path, ["rev-parse", "--verify", "HEAD^{commit}"]).await
}

async fn dirty(path: &Path) -> Result<bool> {
    // Status deliberately hides assume-unchanged and skip-worktree files.
    // Refuse those indexes instead of treating their silence as clean.
    let index = git_command(path, ["ls-files", "-v", "-z"]).await?;
    ensure!(
        index.status.success()
            && index.stdout.split(|byte| *byte == 0).all(|entry| !entry
                .first()
                .is_some_and(|flag| *flag == b'S' || flag.is_ascii_lowercase())),
        "index can hide local changes"
    );
    let output = git_command(
        path,
        [
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
            // Report ignored files too, but not the empty target
            // directories left by marked-artifact reclamation.
            "--ignored=traditional",
        ],
    )
    .await?;
    ensure!(output.status.success(), "status failed");
    Ok(!output.stdout.is_empty())
}

/// Check advertised origin tips instead of trusting a stale tracking ref.
/// Fetch missing objects without updating local branches or FETCH_HEAD.
async fn published(path: &Path, head: &str, session_id: &str) -> Result<bool> {
    let canonical = canonical_session_branch_ref(session_id);
    let legacy = legacy_session_branch_ref(session_id);
    let remote = git_output(
        path,
        [
            "ls-remote",
            "--symref",
            "origin",
            "HEAD",
            &canonical,
            &legacy,
        ],
    )
    .await?;
    let default = parse_remote_head(&remote)?;
    let mut checked_default = false;
    for line in remote.lines() {
        let Some((tip, name)) = line.split_once('\t') else {
            continue;
        };
        if (name != "HEAD" && name != canonical && name != legacy) || tip.starts_with("ref: ") {
            continue;
        }
        ensure!(
            matches!(tip.len(), 40 | 64) && tip.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid tip"
        );
        if tip == head {
            return Ok(true);
        }
        if !git_command(path, ["cat-file", "-e", tip])
            .await?
            .status
            .success()
        {
            let reference = if name == "HEAD" {
                default.as_str()
            } else {
                name
            };
            git_output(
                path,
                [
                    "fetch",
                    "--no-tags",
                    "--no-write-fetch-head",
                    "--refmap=",
                    "origin",
                    reference,
                ],
            )
            .await?;
        }
        match git_command(
            path,
            [
                "--no-replace-objects",
                "merge-base",
                "--is-ancestor",
                head,
                tip,
            ],
        )
        .await?
        .status
        .code()
        {
            Some(0) => return Ok(true),
            Some(1) => checked_default |= name == "HEAD",
            _ => bail!("ancestry unavailable"),
        }
    }
    ensure!(checked_default, "default branch unavailable");
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn git(path: &Path, args: &[&str]) {
        git_output(path, args).await.unwrap();
    }

    #[tokio::test]
    async fn deleted_session_worktree_retains_local_changes_and_unpublished_commits() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let id = "sess-keep";
        let source = root.join("repo");
        git(&root, &["init", "-b", "main", "repo"]).await;
        git(&source, &["config", "user.name", "Test"]).await;
        git(&source, &["config", "user.email", "test@example.org"]).await;
        std::fs::write(source.join("file"), "base").unwrap();
        std::fs::write(source.join(".gitignore"), "/target\n").unwrap();
        git(&source, &["add", "file", ".gitignore"]).await;
        git(&source, &["commit", "-m", "base"]).await;
        git(&root, &["clone", "--bare", "repo", "origin"]).await;
        git(
            &source,
            &[
                "remote",
                "add",
                "origin",
                root.join("origin").to_str().unwrap(),
            ],
        )
        .await;
        let path = root.join(id);
        git(
            &source,
            &[
                "worktree",
                "add",
                "-b",
                "cowboy/sess-keep",
                path.to_str().unwrap(),
            ],
        )
        .await;
        let workspace = capture_cleanup_workspace(&root, id, &path).unwrap();
        let marker = linked_dir(&path).unwrap().join("cowboy-colocated.json");
        std::fs::write(
            marker,
            br#"{"schema":1,"session_id":"sess-keep","preparation_id":"prep-1","worktree_incarnation":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
        )
        .unwrap();
        let target = workspace.observe_source(None).unwrap();
        let attempt = || workspace.reclaim_source(&target);
        std::fs::create_dir(path.join("target")).unwrap();
        std::fs::write(path.join("target/unmarked"), "local").unwrap();
        assert_eq!(attempt().await, Some("dirty"));
        std::fs::remove_file(path.join("target/unmarked")).unwrap();
        let extra = path.join("extra");
        std::fs::write(&extra, "new").unwrap();
        assert_eq!(attempt().await, Some("dirty"));
        std::fs::remove_file(extra).unwrap();
        std::fs::write(path.join("file"), "changed").unwrap();
        assert_eq!(attempt().await, Some("dirty"));
        git(&path, &["update-index", "--assume-unchanged", "file"]).await;
        assert_eq!(attempt().await, Some("check_failed"));
        git(&path, &["update-index", "--no-assume-unchanged", "file"]).await;
        git(&path, &["add", "file"]).await;
        assert_eq!(attempt().await, Some("dirty"));
        git(&path, &["commit", "-m", "local"]).await;
        assert_eq!(attempt().await, Some("unpushed"));
        git(&source, &["remote", "rename", "origin", "offline"]).await;
        assert_eq!(attempt().await, Some("check_failed"));
        assert_eq!(
            std::fs::read_to_string(path.join("file")).unwrap(),
            "changed"
        );
        git(&source, &["remote", "rename", "offline", "origin"]).await;
        git(&path, &["push", "origin", "HEAD"]).await;
        assert_eq!(attempt().await, None);
        assert!(!path.exists());
        assert!(
            git_ref_exists(&source, "refs/heads/cowboy/sess-keep")
                .await
                .unwrap()
        );
    }
}
