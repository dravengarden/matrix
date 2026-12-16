//! Stable Cowboy Code data provider.
//!
//! HTTP handlers depend on these product-level values rather than Git or Zed
//! wire types. The local provider is intentionally replaceable by a
//! version-pinned Zed adapter without changing the browser contract.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::Digest as _;

const MAX_CHANGES: usize = 1_000;
const MAX_HISTORY_COMMITS: usize = 128;
const MAX_COMMIT_FILES: usize = 1_000;
const MAX_DIFF_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;
pub const FILE_PAGE_BYTES: usize = 256 * 1024;
pub const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
const LOCAL_PROVIDER_REVISION: &[u8] = b"local-v2-project-projection";

pub mod checks;
pub mod content_search;
pub(crate) mod git;
pub mod structure;
use git::{contains, git_fetch, git_output, git_path_is_tracked, session_refs};
pub use session_refs::{
    is_session_base_ref, select_session_base_comparison, strip_session_branch_prefix,
};

pub const CANONICAL_SESSION_BRANCH_PREFIX: &str = "matrix/";
pub const LEGACY_SESSION_BRANCH_PREFIX: &str = "cowboy/";
pub const CANONICAL_SESSION_BASE_REF_PREFIX: &str = "refs/matrix/session-bases/";
pub const LEGACY_SESSION_BASE_REF_PREFIX: &str = "refs/cowboy/session-bases/";
pub const CANONICAL_REVIEW_REF_PREFIX: &str = "refs/matrix/review/";
pub const LEGACY_REVIEW_REF_PREFIX: &str = "refs/cowboy/review/";

#[cfg(test)]
mod diff_tests;
#[cfg(test)]
mod file_page_tests;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeChange {
    pub path: String,
    pub old_path: Option<String>,
    pub status: ChangeStatus,
    pub staged: bool,
    pub unstaged: bool,
    /// Changes whenever this entry's diff can: its Git status, the commits it
    /// is compared from, and the worktree file's identity. A reviewer's mark
    /// holds only while it is unchanged. Absent from adapters that predate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// Lines added and removed, when Git can count them: binary and untracked
    /// files have none, and adapters that predate it omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffScope {
    Combined,
    Staged,
    Unstaged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeList {
    pub head: Option<String>,
    pub revision: String,
    pub changes: Vec<CodeChange>,
    pub truncated: bool,
    pub comparison: Option<String>,
    pub default_comparison: Option<String>,
    pub comparisons: Vec<GitComparison>,
    /// This provider understands `committed:<reference>`. Absent from adapters
    /// that predate it, which would refuse such a comparison.
    #[serde(default)]
    pub committed_comparisons: bool,
    /// When Review last fetched the compared branch, if it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at_ms: Option<u64>,
}

/// What a Review fetch left in place; repeating it is harmless.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparisonFetch {
    pub reference: String,
    pub oid: String,
    pub fetched_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitComparison {
    pub reference: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffDocument {
    pub path: String,
    pub text: String,
    pub added: usize,
    pub removed: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDocument {
    pub path: String,
    pub revision: String,
    pub text: String,
    pub size: u64,
    pub truncated: bool,
    pub next_cursor: Option<String>,
    pub limited: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawFileDocument {
    pub path: String,
    pub revision: String,
    pub media_type: String,
    #[serde(with = "base64_std")]
    pub bytes: Vec<u8>,
    pub size: u64,
}

mod base64_std {
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        base64::engine::general_purpose::STANDARD
            .encode(bytes)
            .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(serde::de::Error::custom)
    }
}

pub fn preview_media_type(path: &str) -> Option<&'static str> {
    let ext = Path::new(path)
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())?;
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeManifest {
    pub provider: String,
    pub revision: String,
    pub head: Option<String>,
    pub project: String,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub change_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitSummary {
    pub oid: String,
    pub parents: Vec<String>,
    pub author: String,
    pub authored_at: String,
    pub subject: String,
    pub decorations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitWorktreeSummary {
    pub path: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub bare: bool,
    pub detached: bool,
    pub locked: Option<String>,
    pub prunable: Option<String>,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRepositorySnapshot {
    pub commits: Vec<GitCommitSummary>,
    pub history_truncated: bool,
    pub worktrees: Vec<GitWorktreeSummary>,
    /// What this worktree is changing. Only on the first history page, and
    /// absent from adapters that predate it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<GitChangeTarget>,
}

/// The change a worktree carries, derived from Git alone: its branch, where
/// that branch is published, and the branch it would merge into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitChangeTarget {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub change_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<GitTrackedReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<GitTrackedReference>,
}

/// A reference `HEAD` is measured against, in commits reachable from only one
/// side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitTrackedReference {
    pub reference: String,
    pub label: String,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitFile {
    pub path: String,
    pub old_path: Option<String>,
    pub status: ChangeStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitDetail {
    pub oid: String,
    pub parents: Vec<String>,
    pub author: String,
    pub author_email: String,
    pub authored_at: String,
    pub message: String,
    pub files: Vec<GitCommitFile>,
    pub files_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeTreeEntry {
    pub name: String,
    pub path: String,
    pub is_directory: bool,
    pub ignored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeTreePage {
    pub entries: Vec<CodeTreeEntry>,
    pub truncated: bool,
}

pub trait CodeProvider {
    fn manifest(&self) -> Result<WorktreeManifest, String>;
    fn directory(&self, relative: &str, limit: usize) -> Result<CodeTreePage, String>;
    fn search(&self, query: &str, limit: usize) -> Vec<String>;
    fn changes(&self, comparison: Option<&str>) -> Result<ChangeList, String>;
    fn repository(&self, after: Option<&str>) -> Result<GitRepositorySnapshot, String>;
    fn commit(&self, oid: &str) -> Result<GitCommitDetail, String>;
    fn commit_diff(&self, oid: &str, relative: &str) -> Result<DiffDocument, String>;
    fn diff_snapshot(
        &self,
        relative: &str,
        context: usize,
        show_whitespace: bool,
        scope: DiffScope,
        comparison: Option<&str>,
    ) -> Result<DiffDocument, String>;
    fn file_page(&self, relative: &str, cursor: Option<&str>) -> Result<FileDocument, String>;
}

pub struct LocalCodeProvider {
    root: PathBuf,
    aggregate_root: Option<PathBuf>,
}

impl LocalCodeProvider {
    #[must_use]
    pub fn new(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref().to_path_buf();
        Self {
            aggregate_root: aggregate_checkout_root(&root),
            root,
        }
    }

    fn projected_projects(&self) -> Vec<(String, PathBuf)> {
        let Some(aggregate_root) = self.aggregate_root.as_deref() else {
            return Vec::new();
        };
        let definitions = aggregate_root.join("project-defs");
        let projects = aggregate_root.join("projects");
        let Ok(children) = std::fs::read_dir(&definitions) else {
            return Vec::new();
        };
        let mut projected = children
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                if name.starts_with('.')
                    || !entry.path().join("project.toml").is_file()
                    || !projects.join(&name).is_dir()
                {
                    return None;
                }
                Some((name.clone(), projects.join(name)))
            })
            .collect::<Vec<_>>();
        projected.sort_by(|left, right| left.0.cmp(&right.0));
        projected
    }

    /// Map a Code-tree path onto the Zed worktree that can actually open it.
    /// Session-local files stay on this checkout. Aggregate
    /// `projects/<name>/...` files are registered checkouts outside the
    /// session worktree and must be leased there, or hover/outline always
    /// fail with "buffer is not open".
    #[must_use]
    pub fn language_buffer_key(&self, relative: &str) -> Option<(PathBuf, PathBuf)> {
        let relative = Path::new(relative);
        if relative.is_absolute()
            || relative
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
        {
            return None;
        }
        let local = self.root.join(relative);
        if let Ok(canonical) = local.canonicalize() {
            let Ok(canonical_root) = self.root.canonicalize() else {
                return None;
            };
            if canonical.starts_with(&canonical_root) && canonical.is_file() {
                return Some((canonical_root, relative.to_path_buf()));
            }
        }
        let (project_root, inner) = self.projected_path(relative)?;
        let canonical_root = project_root.canonicalize().ok()?;
        let canonical = project_root.join(&inner).canonicalize().ok()?;
        if !canonical.starts_with(&canonical_root) || !canonical.is_file() {
            return None;
        }
        Some((canonical_root, inner))
    }

    fn projected_path(&self, relative: &Path) -> Option<(PathBuf, PathBuf)> {
        let mut components = relative.components();
        if !matches!(
            components.next()?,
            Component::Normal(component) if component == std::ffi::OsStr::new("projects")
        ) {
            return None;
        }
        let Component::Normal(project) = components.next()? else {
            return None;
        };
        let project = project.to_str()?;
        let (_, source) = self
            .projected_projects()
            .into_iter()
            .find(|(name, _)| name == project)?;
        let inner = components.collect::<PathBuf>();
        Some((source, inner))
    }

    fn resolved_file(&self, relative: &Path) -> Result<PathBuf, String> {
        let local = self.root.join(relative);
        if let Ok(canonical) = local.canonicalize() {
            let canonical_root = self
                .root
                .canonicalize()
                .map_err(|error| format!("workspace unavailable: {error}"))?;
            if canonical.starts_with(canonical_root) && canonical.is_file() {
                return Ok(canonical);
            }
        }
        let (project_root, inner) = self
            .projected_path(relative)
            .ok_or_else(|| "file not found".to_owned())?;
        let canonical_root = project_root
            .canonicalize()
            .map_err(|_| "file not found".to_owned())?;
        let canonical = project_root
            .join(inner)
            .canonicalize()
            .map_err(|_| "file not found".to_owned())?;
        if !canonical.starts_with(canonical_root) || !canonical.is_file() {
            return Err("file not found".to_owned());
        }
        Ok(canonical)
    }

    fn head(&self) -> Option<String> {
        git_output(&self.root, &["rev-parse", "--short=12", "HEAD"], 128)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    }

    fn branch(&self) -> Option<String> {
        git_output(
            &self.root,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            1024,
        )
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    }

    fn comparisons(&self) -> Result<(Vec<GitComparison>, Option<String>), String> {
        let bytes = git_output(
            &self.root,
            &[
                "for-each-ref",
                "--format=%(refname)%00%(symref)%00",
                "refs/heads",
                "refs/remotes",
            ],
            1024 * 1024,
        )?;
        let current = self.branch().map(|branch| format!("refs/heads/{branch}"));
        let mut fields = bytes.split(|byte| *byte == 0);
        let mut comparisons = Vec::new();
        while let Some(raw_reference) = fields.next() {
            let reference = String::from_utf8_lossy(raw_reference).trim().to_owned();
            let symref = String::from_utf8_lossy(fields.next().unwrap_or_default())
                .trim()
                .to_owned();
            if reference.is_empty() || !symref.is_empty() || current.as_deref() == Some(&reference)
            {
                continue;
            }
            let label = reference
                .strip_prefix("refs/heads/")
                .or_else(|| reference.strip_prefix("refs/remotes/"))
                .unwrap_or(&reference)
                .to_owned();
            comparisons.push(GitComparison { reference, label });
        }
        comparisons.sort_by(|left, right| left.label.cmp(&right.label));
        comparisons.dedup_by(|left, right| left.reference == right.reference);
        // An isolated worktree keeps where its session started, under the id
        // its branch carries. Other branches have no such record to compare.
        if let Some(reference) = session_refs::resolve_session_base(&self.root)? {
            comparisons.push(GitComparison {
                reference,
                label: "session start".to_owned(),
            });
        }

        let remote_head = git_output(
            &self.root,
            &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
            1024,
        )
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| comparisons.iter().any(|item| item.reference == *value));
        let default_comparison = remote_head.or_else(|| {
            [
                "refs/remotes/origin/main",
                "refs/heads/main",
                "refs/remotes/origin/master",
                "refs/heads/master",
            ]
            .into_iter()
            .find(|candidate| comparisons.iter().any(|item| item.reference == *candidate))
            .map(str::to_owned)
        });
        Ok((comparisons, default_comparison))
    }

    /// Lines per path for a diff range. Counts decorate the list, so a failure
    /// leaves them out rather than losing the changes.
    fn line_counts(&self, range: &[&str]) -> LineCounts {
        let mut args = vec!["diff", "--numstat", "-z", "-M"];
        args.extend(range);
        args.push("--");
        git_output(&self.root, &args, 4 * 1024 * 1024)
            .map(|bytes| parse_numstat(&bytes))
            .unwrap_or_default()
    }

    /// A fetched copy of a remote branch, once it is at least as new as the
    /// remote-tracking ref. An agent's own fetch moves only the latter.
    fn freshest_reference(&self, reference: &str) -> String {
        session_refs::freshest_review_reference(&self.root, reference)
    }

    fn fetched_at_ms(&self, reference: &str) -> Option<u64> {
        session_refs::review_fetched_at_ms(&self.root, reference)
    }

    /// Fetch one remote branch into Review's own ref namespace, from the
    /// remote the repository already names. Agent-visible refs do not move.
    pub fn fetch_comparison(&self, comparison: &str) -> Result<ComparisonFetch, String> {
        let (reference, _) = split_comparison(comparison);
        ensure_git_worktree(&self.root)?;
        let (comparisons, _) = self.comparisons()?;
        if !comparisons.iter().any(|item| item.reference == reference) {
            return Err("comparison branch is unavailable".to_owned());
        }
        let tracked = reference
            .strip_prefix("refs/remotes/")
            .ok_or("only a remote branch can be fetched")?;
        let remotes = git_output(&self.root, &["remote"], 64 * 1024)?;
        let remotes = String::from_utf8_lossy(&remotes);
        let (remote, branch) = remotes
            .lines()
            .find_map(|remote| {
                tracked
                    .strip_prefix(remote)
                    .and_then(|rest| rest.strip_prefix('/'))
                    .map(|branch| (remote, branch))
            })
            .filter(|(_, branch)| *branch != "HEAD")
            .ok_or("this branch has no remote to fetch from")?;
        let review = session_refs::canonical_review_reference(reference)
            .ok_or("only a remote branch can be fetched")?;
        git_fetch(
            &self.root,
            remote,
            &format!("+refs/heads/{branch}:{review}"),
        )?;
        let oid = git_output(&self.root, &["rev-parse", "--verify", &review], 256)?;
        Ok(ComparisonFetch {
            reference: reference.to_owned(),
            oid: String::from_utf8_lossy(&oid).trim().to_owned(),
            fetched_at_ms: self.fetched_at_ms(reference),
        })
    }

    fn comparison_base(&self, comparison: &str) -> Result<String, String> {
        let (reference, _) = split_comparison(comparison);
        let (comparisons, _) = self.comparisons()?;
        if !comparisons.iter().any(|item| item.reference == reference) {
            return Err("comparison branch is unavailable".to_owned());
        }
        let reference = self.freshest_reference(reference);
        let bytes = git_output(&self.root, &["merge-base", &reference, "HEAD"], 128)?;
        let oid = String::from_utf8(bytes).map_err(|_| "invalid merge base".to_owned())?;
        let oid = oid.trim();
        safe_oid(oid)?;
        Ok(oid.to_owned())
    }

    fn repository_identity(&self) -> (String, Option<String>) {
        let top_level = git_output(
            &self.root,
            &["rev-parse", "--path-format=absolute", "--show-toplevel"],
            4096,
        )
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|value| PathBuf::from(value.trim()));
        let common_dir = git_output(
            &self.root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            4096,
        )
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map(|value| PathBuf::from(value.trim()));
        let repository_root = common_dir
            .as_deref()
            .and_then(Path::parent)
            .filter(|path| path.file_name().is_some())
            .or(top_level.as_deref())
            .unwrap_or(&self.root);
        let project = repository_root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("worktree")
            .to_owned();
        let worktree = top_level
            .as_deref()
            .filter(|path| *path != repository_root)
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .map(str::to_owned);
        (project, worktree)
    }

    fn tracked_reference(&self, reference: String, label: String) -> Option<GitTrackedReference> {
        let range = format!("{}...HEAD", self.freshest_reference(&reference));
        let counts = git_output(
            &self.root,
            &["rev-list", "--left-right", "--count", &range, "--"],
            128,
        )
        .ok()?;
        let counts = String::from_utf8(counts).ok()?;
        let mut counts = counts.split_whitespace().map(str::parse::<u32>);
        let behind = counts.next()?.ok()?;
        let ahead = counts.next()?.ok()?;
        Some(GitTrackedReference {
            reference,
            label,
            ahead,
            behind,
        })
    }

    fn change_target(&self) -> GitChangeTarget {
        let line = |args: &[&str]| {
            git_output(&self.root, args, 4096)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let upstream = line(&["rev-parse", "--symbolic-full-name", "@{upstream}"])
            .filter(|reference| reference.starts_with("refs/"))
            .and_then(|reference| {
                let label = reference
                    .strip_prefix("refs/remotes/")
                    .or_else(|| reference.strip_prefix("refs/heads/"))
                    .unwrap_or(&reference)
                    .to_owned();
                self.tracked_reference(reference, label)
            });
        let base = self
            .comparisons()
            .ok()
            .and_then(|(comparisons, default)| {
                let default = default?;
                comparisons
                    .into_iter()
                    .find(|item| item.reference == default)
            })
            .and_then(|item| self.tracked_reference(item.reference, item.label));
        let change_count = git_output(
            &self.root,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
            4 * 1024 * 1024,
        )
        .map_or(0, |status| Self::status_change_count(&status));
        GitChangeTarget {
            branch: self.branch(),
            head: line(&["rev-parse", "HEAD"]),
            change_count,
            upstream,
            base,
        }
    }

    /// Cheap identity of one listed change: metadata only, never file bytes,
    /// so a list of a thousand changes costs a thousand `stat` calls.
    fn change_fingerprint(&self, anchor: Option<&str>, change: &CodeChange) -> String {
        let mut digest = sha2::Sha256::new();
        digest.update(LOCAL_PROVIDER_REVISION);
        for part in [
            anchor.unwrap_or(""),
            change.path.as_str(),
            change.old_path.as_deref().unwrap_or(""),
        ] {
            digest.update([0]);
            digest.update(part.as_bytes());
        }
        digest.update([
            change.status as u8,
            u8::from(change.staged),
            u8::from(change.unstaged),
        ]);
        match safe_relative(&change.path)
            .ok()
            .and_then(|relative| std::fs::symlink_metadata(self.root.join(relative)).ok())
        {
            Some(metadata) => digest.update(file_revision(Path::new(""), &metadata).as_bytes()),
            None => digest.update(b"absent"),
        }
        format!("{:x}", digest.finalize())
    }

    fn worktree_revision(head: Option<&str>, status: &[u8]) -> String {
        let mut digest = sha2::Sha256::new();
        digest.update(LOCAL_PROVIDER_REVISION);
        digest.update([0]);
        if let Some(head) = head {
            digest.update(head.as_bytes());
        }
        digest.update([0]);
        digest.update(status);
        format!("{:x}", digest.finalize())
    }

    fn status_change_count(status: &[u8]) -> usize {
        let mut fields = status
            .split(|byte| *byte == 0)
            .filter(|field| !field.is_empty());
        let mut count = 0;
        while let Some(field) = fields.next() {
            if field.len() < 4 {
                continue;
            }
            count += 1;
            let xy = &field[..2];
            if xy.contains(&b'R') || xy.contains(&b'C') {
                // Porcelain v1 -z emits the second rename/copy path as the next
                // NUL-delimited field; it belongs to the same changed file.
                let _ = fields.next();
            }
        }
        count
    }

    #[cfg(test)]
    fn file(&self, relative: &str) -> Result<FileDocument, String> {
        self.file_page(relative, None)
    }

    fn history_page(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<GitRepositorySnapshot, String> {
        ensure_git_worktree(&self.root)?;
        let limit = limit.max(1);
        let skip = match after {
            None => 0,
            Some(oid) => history_skip_after(
                &git_output(
                    &self.root,
                    &["rev-list", "--all", "--topo-order"],
                    8 * 1024 * 1024,
                )?,
                safe_oid(oid)?,
            )?,
        };
        let max_count = format!("--max-count={}", limit + 1);
        let skip_flag = format!("--skip={skip}");
        let log = git_output(
            &self.root,
            &[
                "log",
                "--all",
                "--topo-order",
                "--date=iso-strict",
                &skip_flag,
                &max_count,
                "--format=%H%x1f%P%x1f%an%x1f%aI%x1f%s%x1f%D%x1e",
            ],
            4 * 1024 * 1024,
        )?;
        let mut commits = parse_git_history(&log);
        let history_truncated = commits.len() > limit;
        commits.truncate(limit);
        let worktree_bytes = git_output(
            &self.root,
            &["worktree", "list", "--porcelain"],
            1024 * 1024,
        )?;
        let current = self
            .root
            .canonicalize()
            .map_err(|error| error.to_string())?;
        Ok(GitRepositorySnapshot {
            commits,
            history_truncated,
            worktrees: parse_git_worktrees(&worktree_bytes, &current),
            target: after.is_none().then(|| self.change_target()),
        })
    }
}

impl CodeProvider for LocalCodeProvider {
    fn manifest(&self) -> Result<WorktreeManifest, String> {
        ensure_git_worktree(&self.root)?;
        let status = git_output(
            &self.root,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
            4 * 1024 * 1024,
        )?;
        let head = self.head();
        let (project, worktree) = self.repository_identity();
        Ok(WorktreeManifest {
            provider: "local".to_owned(),
            revision: Self::worktree_revision(head.as_deref(), &status),
            head,
            project,
            branch: self.branch(),
            worktree,
            change_count: Self::status_change_count(&status),
        })
    }

    fn directory(&self, relative: &str, limit: usize) -> Result<CodeTreePage, String> {
        let relative_path = if relative.is_empty() {
            PathBuf::new()
        } else {
            safe_relative(relative)?
        };
        let local = crate::files::directory(&self.root, relative, limit);
        let (mut entries, mut truncated) = if let Ok(page) = local {
            page
        } else if let Some((project_root, inner)) = self.projected_path(&relative_path) {
            let inner = inner.to_string_lossy();
            let (entries, truncated) =
                crate::files::directory(&project_root, &inner, limit).map_err(str::to_owned)?;
            // `files::directory` returns paths relative to the project root,
            // including `inner` (for example, `docs/architecture` when the
            // requested virtual path is `projects/cowboy/docs`). Prefix with
            // the virtual project root, not the requested directory, or every
            // nested projected page repeats its current directory segment.
            let project_prefix = relative_path
                .components()
                .take(2)
                .map(|component| component.as_os_str())
                .collect::<PathBuf>();
            (
                entries
                    .into_iter()
                    .map(|mut entry| {
                        entry.path = project_prefix
                            .join(&entry.path)
                            .to_string_lossy()
                            .replace('\\', "/");
                        entry
                    })
                    .collect(),
                truncated,
            )
        } else {
            return Err("directory not found".to_owned());
        };
        if relative == "projects" {
            for (name, _) in self.projected_projects() {
                if entries.iter().any(|entry| entry.name == name) {
                    continue;
                }
                entries.push(crate::files::DirectoryEntry {
                    name: name.clone(),
                    path: format!("projects/{name}"),
                    is_directory: true,
                    ignored: false,
                });
            }
            entries.sort_by(|left, right| left.name.cmp(&right.name));
            truncated |= entries.len() > limit;
            entries.truncate(limit);
        }
        Ok(CodeTreePage {
            entries: entries
                .into_iter()
                .map(|entry| CodeTreeEntry {
                    name: entry.name,
                    path: entry.path,
                    is_directory: entry.is_directory,
                    ignored: entry.ignored,
                })
                .collect(),
            truncated,
        })
    }

    fn search(&self, query: &str, limit: usize) -> Vec<String> {
        crate::files::search(&self.root, query, limit)
    }

    fn changes(&self, comparison: Option<&str>) -> Result<ChangeList, String> {
        ensure_git_worktree(&self.root)?;
        let status = git_output(
            &self.root,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
            4 * 1024 * 1024,
        )?;
        let (comparisons, default_comparison) = self.comparisons()?;
        if let Some(comparison) = comparison {
            let base = self.comparison_base(comparison)?;
            let (_, committed) = split_comparison(comparison);
            let mut range = vec![base.as_str()];
            if committed {
                range.push("HEAD");
            }
            let mut name_status = vec!["diff", "--name-status", "-z", "-M"];
            name_status.extend(&range);
            name_status.push("--");
            let output = git_output(&self.root, &name_status, 4 * 1024 * 1024)?;
            let mut files = parse_commit_files(&output);
            if !committed {
                let tracked = files
                    .iter()
                    .map(|file| file.path.as_str())
                    .collect::<std::collections::HashSet<_>>();
                let mut untracked = status
                    .split(|byte| *byte == 0)
                    .filter(|field| field.starts_with(b"?? "))
                    .map(|field| String::from_utf8_lossy(&field[3..]).into_owned())
                    .filter(|path| !tracked.contains(path.as_str()))
                    .map(|path| GitCommitFile {
                        path,
                        old_path: None,
                        status: ChangeStatus::Untracked,
                    })
                    .collect::<Vec<_>>();
                files.append(&mut untracked);
            }
            let truncated = files.len() > MAX_CHANGES;
            files.truncate(MAX_CHANGES);
            let head = self.head();
            let mut revision_input = output;
            revision_input.extend_from_slice(&status);
            revision_input.extend_from_slice(comparison.as_bytes());
            revision_input.extend_from_slice(base.as_bytes());
            let anchor = format!("{base}\0{}", head.as_deref().unwrap_or(""));
            let counts = self.line_counts(&range);
            return Ok(ChangeList {
                revision: Self::worktree_revision(head.as_deref(), &revision_input),
                changes: files
                    .into_iter()
                    .map(|file| {
                        let mut change = CodeChange {
                            path: file.path,
                            old_path: file.old_path,
                            status: file.status,
                            staged: false,
                            unstaged: false,
                            fingerprint: None,
                            additions: None,
                            deletions: None,
                        };
                        change.fingerprint = Some(self.change_fingerprint(Some(&anchor), &change));
                        apply_line_counts(&mut change, &counts);
                        change
                    })
                    .collect(),
                head,
                truncated,
                comparison: Some(comparison.to_owned()),
                default_comparison,
                comparisons,
                committed_comparisons: true,
                fetched_at_ms: self.fetched_at_ms(split_comparison(comparison).0),
            });
        }
        let mut fields = status
            .split(|byte| *byte == 0)
            .filter(|field| !field.is_empty());
        let mut changes = Vec::new();
        while let Some(field) = fields.next() {
            if field.len() < 4 {
                continue;
            }
            let xy = &field[..2];
            let path = String::from_utf8_lossy(&field[3..]).into_owned();
            let renamed = xy.contains(&b'R') || xy.contains(&b'C');
            let old_path = if renamed {
                fields
                    .next()
                    .map(|value| String::from_utf8_lossy(value).into_owned())
            } else {
                None
            };
            changes.push(CodeChange {
                path,
                old_path,
                status: classify_status(xy),
                staged: has_staged_change(xy),
                unstaged: has_unstaged_change(xy),
                fingerprint: None,
                additions: None,
                deletions: None,
            });
            if changes.len() > MAX_CHANGES {
                break;
            }
        }
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        let truncated = changes.len() > MAX_CHANGES;
        changes.truncate(MAX_CHANGES);
        let head = self.head();
        let counts = head
            .as_deref()
            .map_or_else(LineCounts::new, |head| self.line_counts(&[head]));
        for change in &mut changes {
            change.fingerprint = Some(self.change_fingerprint(head.as_deref(), change));
            apply_line_counts(change, &counts);
        }
        Ok(ChangeList {
            revision: Self::worktree_revision(head.as_deref(), &status),
            head,
            changes,
            truncated,
            comparison: None,
            default_comparison,
            comparisons,
            committed_comparisons: true,
            fetched_at_ms: None,
        })
    }

    fn repository(&self, after: Option<&str>) -> Result<GitRepositorySnapshot, String> {
        self.history_page(after, MAX_HISTORY_COMMITS)
    }

    fn commit(&self, oid: &str) -> Result<GitCommitDetail, String> {
        ensure_git_worktree(&self.root)?;
        let oid = safe_oid(oid)?;
        let metadata = git_output(
            &self.root,
            &[
                "show",
                "-s",
                "--date=iso-strict",
                "--format=%H%x00%P%x00%an%x00%ae%x00%aI%x00%B",
                oid,
            ],
            256 * 1024,
        )?;
        let mut fields = metadata.splitn(6, |byte| *byte == 0);
        let resolved_oid = utf8_field(fields.next(), "commit oid")?;
        let parents = utf8_field(fields.next(), "commit parents")?
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let author = utf8_field(fields.next(), "commit author")?;
        let author_email = utf8_field(fields.next(), "commit author email")?;
        let authored_at = utf8_field(fields.next(), "commit date")?;
        let message = String::from_utf8_lossy(fields.next().unwrap_or_default())
            .trim_end()
            .to_owned();
        let changed = git_output(
            &self.root,
            &[
                "show",
                "--root",
                "--first-parent",
                "--format=",
                "--name-status",
                "-z",
                "-M",
                oid,
                "--",
            ],
            4 * 1024 * 1024,
        )?;
        let mut files = parse_commit_files(&changed);
        let files_truncated = files.len() > MAX_COMMIT_FILES;
        files.truncate(MAX_COMMIT_FILES);
        Ok(GitCommitDetail {
            oid: resolved_oid,
            parents,
            author,
            author_email,
            authored_at,
            message,
            files,
            files_truncated,
        })
    }

    fn commit_diff(&self, oid: &str, relative: &str) -> Result<DiffDocument, String> {
        ensure_git_worktree(&self.root)?;
        let oid = safe_oid(oid)?;
        let relative = safe_relative(relative)?;
        let display = relative.to_string_lossy().replace('\\', "/");
        let bytes = git_output(
            &self.root,
            &[
                "show",
                "--first-parent",
                "--format=",
                "--no-ext-diff",
                "--no-color",
                "--find-renames",
                "--unified=3",
                oid,
                "--",
                &display,
            ],
            MAX_DIFF_SNAPSHOT_BYTES + 1,
        )?;
        let truncated = bytes.len() > MAX_DIFF_SNAPSHOT_BYTES;
        let text =
            String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_DIFF_SNAPSHOT_BYTES)]).to_string();
        let (added, removed) = count_diff_lines(&text);
        Ok(DiffDocument {
            path: display,
            text,
            added,
            removed,
            truncated,
        })
    }

    fn diff_snapshot(
        &self,
        relative: &str,
        context: usize,
        show_whitespace: bool,
        scope: DiffScope,
        comparison: Option<&str>,
    ) -> Result<DiffDocument, String> {
        let relative = safe_relative(relative)?;
        ensure_git_worktree(&self.root)?;
        let path = relative.to_string_lossy().replace('\\', "/");
        let mut args = vec![
            "diff".to_owned(),
            "--no-ext-diff".to_owned(),
            "--no-color".to_owned(),
            format!("--unified={}", context.min(100)),
        ];
        if !show_whitespace {
            args.push("--ignore-all-space".to_owned());
        }
        match (comparison, scope) {
            (Some(comparison), _) => {
                args.push(self.comparison_base(comparison)?);
                if split_comparison(comparison).1 {
                    args.push("HEAD".to_owned());
                }
            }
            (None, DiffScope::Combined) => {
                let base = if let Some(head) = self.head() {
                    head
                } else {
                    // An unborn worktree is compared with the empty tree. Ask
                    // Git for its hash so SHA-256 repositories work too. This
                    // computes the object ID without writing an object/index.
                    let empty_tree =
                        git_output(&self.root, &["hash-object", "-t", "tree", "--stdin"], 128)?;
                    let oid = String::from_utf8(empty_tree)
                        .map_err(|_| "invalid empty tree oid".to_owned())?;
                    safe_oid(oid.trim())?.to_owned()
                };
                args.push(base);
            }
            (None, DiffScope::Staged) => {
                // With no explicit tree, Git handles the unborn HEAD case.
                args.push("--cached".to_owned());
            }
            (None, DiffScope::Unstaged) => {}
        }
        let base_args = args.clone();
        args.extend(["--".to_owned(), path.clone()]);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut bytes = git_output(&self.root, &refs, MAX_DIFF_SNAPSHOT_BYTES + 1)?;
        // A literal pathspec hides the other side of a rename, so a moved file
        // reads as a whole-file addition or deletion. Only then, ask Git for
        // the pairing and diff the two literal paths together.
        if (contains(&bytes, b"\nnew file mode ") || contains(&bytes, b"\ndeleted file mode "))
            && let Some((from, to)) = rename_partner(&self.root, &base_args, &path)
        {
            let mut paired = base_args;
            paired.extend(["-M".to_owned(), "--".to_owned(), from, to]);
            let refs: Vec<&str> = paired.iter().map(String::as_str).collect();
            bytes = git_output(&self.root, &refs, MAX_DIFF_SNAPSHOT_BYTES + 1)?;
        }
        let committed = comparison.is_some_and(|comparison| split_comparison(comparison).1);
        if bytes.is_empty()
            && !committed
            && scope != DiffScope::Staged
            && !git_path_is_tracked(&self.root, &path)
        {
            bytes = untracked_diff(&self.root, &relative, MAX_DIFF_SNAPSHOT_BYTES + 1)?;
        }
        let truncated = bytes.len() > MAX_DIFF_SNAPSHOT_BYTES;
        bytes.truncate(MAX_DIFF_SNAPSHOT_BYTES);
        while std::str::from_utf8(&bytes).is_err() && !bytes.is_empty() {
            bytes.pop();
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let (added, removed) = count_diff_lines(&text);
        Ok(DiffDocument {
            path,
            text,
            added,
            removed,
            truncated,
        })
    }

    fn file_page(&self, relative: &str, cursor: Option<&str>) -> Result<FileDocument, String> {
        let relative = safe_relative(relative)?;
        let canonical_file = self.resolved_file(&relative)?;
        let mut file = File::open(&canonical_file).map_err(|error| error.to_string())?;
        let size = file.metadata().map_err(|error| error.to_string())?.len();
        let metadata = file.metadata().map_err(|error| error.to_string())?;
        let revision = file_revision(&relative, &metadata);
        let offset = match cursor {
            Some(cursor) => {
                let (cursor_revision, offset) = parse_file_cursor(cursor)?;
                if cursor_revision != revision {
                    return Err("file snapshot changed".to_owned());
                }
                offset
            }
            None => 0,
        };
        let available = size.min(MAX_FILE_BYTES as u64) as usize;
        if offset >= available && !(offset == 0 && available == 0) {
            return Err("invalid file cursor".to_owned());
        }
        file.seek(SeekFrom::Start(offset as u64))
            .map_err(|error| error.to_string())?;
        let read_limit = available.saturating_sub(offset).min(FILE_PAGE_BYTES + 4);
        let mut bytes = Vec::with_capacity(read_limit);
        file.take(read_limit as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        let (text, unread_valid_text) =
            file_page_text(&bytes, offset as u64 + (bytes.len() as u64) < size)?;
        let has_next = offset + bytes.len() < available || unread_valid_text;
        if text.is_empty() && has_next {
            return Err("file snapshot changed".to_owned());
        }
        let next_offset = offset + text.len();
        let next_cursor = has_next.then(|| format!("{revision}:{next_offset}"));
        let limited = size > MAX_FILE_BYTES as u64;
        Ok(FileDocument {
            path: relative.to_string_lossy().replace('\\', "/"),
            revision,
            text,
            size,
            truncated: next_cursor.is_some() || limited,
            next_cursor,
            limited,
        })
    }
}

impl LocalCodeProvider {
    pub fn file_raw(&self, relative: &str) -> Result<RawFileDocument, String> {
        let media_type = preview_media_type(relative)
            .ok_or_else(|| "file is not a previewable media type".to_owned())?;
        let relative = safe_relative(relative)?;
        let canonical_file = self.resolved_file(&relative)?;
        let metadata = canonical_file
            .metadata()
            .map_err(|error| error.to_string())?;
        if metadata.len() > MAX_FILE_BYTES as u64 {
            return Err("file too large".to_owned());
        }
        let bytes = std::fs::read(&canonical_file).map_err(|error| error.to_string())?;
        let size = u64::try_from(bytes.len()).map_err(|error| error.to_string())?;
        Ok(RawFileDocument {
            path: relative.to_string_lossy().replace('\\', "/"),
            revision: file_revision(&relative, &metadata),
            media_type: media_type.to_owned(),
            bytes,
            size,
        })
    }
}

fn file_revision(relative: &Path, metadata: &std::fs::Metadata) -> String {
    let mut digest = sha2::Sha256::new();
    digest.update(relative.to_string_lossy().as_bytes());
    for value in [
        metadata.dev(),
        metadata.ino(),
        metadata.size(),
        metadata.mtime() as u64,
        metadata.mtime_nsec() as u64,
        metadata.ctime() as u64,
        metadata.ctime_nsec() as u64,
    ] {
        digest.update(value.to_le_bytes());
    }
    format!("{:x}", digest.finalize())
}

#[cfg(feature = "full")]
pub fn cached_file_page(
    relative: &str,
    bytes: Vec<u8>,
    revision: String,
    cursor: Option<&str>,
) -> Result<FileDocument, String> {
    let size = u64::try_from(bytes.len()).map_err(|error| error.to_string())?;
    let offset = match cursor {
        Some(cursor) => {
            let (cursor_revision, offset) = parse_file_cursor(cursor)?;
            if cursor_revision != revision {
                return Err("file snapshot changed".to_owned());
            }
            offset
        }
        None => 0,
    };
    let available = bytes.len().min(MAX_FILE_BYTES);
    if offset >= available && !(offset == 0 && available == 0) {
        return Err("invalid file cursor".to_owned());
    }
    let page = &bytes[offset..available.min(offset + FILE_PAGE_BYTES + 4)];
    let (text, unread_valid_text) = file_page_text(page, offset + page.len() < bytes.len())?;
    let has_next = offset + page.len() < available || unread_valid_text;
    if text.is_empty() && has_next {
        return Err("file snapshot changed".to_owned());
    }
    let next_offset = offset + text.len();
    let limited = bytes.len() > MAX_FILE_BYTES;
    Ok(FileDocument {
        path: relative.to_owned(),
        revision: revision.clone(),
        text,
        size,
        truncated: has_next || limited,
        next_cursor: has_next.then(|| format!("{revision}:{next_offset}")),
        limited,
    })
}

/// Return one complete UTF-8 page and whether this read contains more valid text.
/// A partial code point is allowed only at a read/view boundary, never actual EOF.
fn file_page_text(bytes: &[u8], more_in_file: bool) -> Result<(String, bool), String> {
    if bytes.contains(&0) {
        return Err("binary file".to_owned());
    }
    let valid = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() && more_in_file => {
            std::str::from_utf8(&bytes[..error.valid_up_to()])
                .expect("UTF-8 decoder identified a valid prefix")
        }
        Err(_) => return Err("file is not UTF-8".to_owned()),
    };
    let mut end = valid.len().min(FILE_PAGE_BYTES);
    while !valid.is_char_boundary(end) {
        end -= 1;
    }
    if (end < valid.len() || more_in_file)
        && let Some(newline) = valid[..end].rfind('\n')
    {
        end = newline + 1;
    }
    Ok((valid[..end].to_owned(), end < valid.len()))
}

pub fn parse_file_cursor(cursor: &str) -> Result<(&str, usize), String> {
    let (revision, offset) = cursor
        .rsplit_once(':')
        .ok_or_else(|| "invalid file cursor".to_owned())?;
    if revision.len() != 64 || !revision.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid file cursor".to_owned());
    }
    let offset = offset
        .parse::<usize>()
        .map_err(|_| "invalid file cursor".to_owned())?;
    Ok((revision, offset))
}

fn utf8_field(field: Option<&[u8]>, name: &str) -> Result<String, String> {
    let field = field.ok_or_else(|| format!("missing {name}"))?;
    String::from_utf8(field.to_vec()).map_err(|_| format!("invalid {name}"))
}

fn history_skip_after(listed: &[u8], after: &str) -> Result<usize, String> {
    let after = after.as_bytes();
    let mut skip = 0;
    for line in listed.split(|&byte| byte == b'\n') {
        let hash = line.trim_ascii();
        if hash.is_empty() {
            continue;
        }
        skip += 1;
        if hash == after || (after.len() >= 7 && hash.starts_with(after)) {
            return Ok(skip);
        }
    }
    Err("history cursor is not in this repository".to_owned())
}

fn safe_oid(oid: &str) -> Result<&str, String> {
    if (7..=64).contains(&oid.len()) && oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(oid)
    } else {
        Err("invalid commit oid".to_owned())
    }
}

/// Whether `path` is a worktree the repository at `root` itself lists. The
/// candidate's own `.git` pointer is its claim, so the proof comes from `root`.
/// The path must already be canonical, spelled exactly as Git reports it.
#[must_use]
pub fn is_repository_worktree(root: &Path, path: &Path) -> bool {
    if !std::fs::canonicalize(path).is_ok_and(|canonical| canonical.as_os_str() == path.as_os_str())
    {
        return false;
    }
    let Ok(listed) = git_output(
        root,
        &["worktree", "list", "--porcelain", "-z"],
        4 * 1024 * 1024,
    ) else {
        return false;
    };
    listed
        .split(|byte| *byte == 0)
        .filter_map(|line| line.strip_prefix(b"worktree "))
        .any(|listed| listed == path.as_os_str().as_encoded_bytes())
}

type LineCounts = std::collections::HashMap<String, (u32, u32)>;

/// `committed:<reference>` stops at `HEAD`; a bare reference runs to the
/// working tree. Both start from the merge base.
fn split_comparison(comparison: &str) -> (&str, bool) {
    comparison
        .strip_prefix("committed:")
        .map_or((comparison, false), |reference| (reference, true))
}

fn safe_relative(relative: &str) -> Result<PathBuf, String> {
    let path = Path::new(relative);
    if relative.is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err("invalid path".to_owned());
    }
    Ok(path.to_path_buf())
}

fn aggregate_checkout_root(root: &Path) -> Option<PathBuf> {
    let common_dir = git_output(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        4096,
    )
    .ok()
    .and_then(|bytes| String::from_utf8(bytes).ok())?;
    let common_dir = PathBuf::from(common_dir.trim()).canonicalize().ok()?;
    if common_dir.file_name()? != std::ffi::OsStr::new(".git") {
        return None;
    }
    let checkout = common_dir.parent()?.canonicalize().ok()?;
    (checkout.join("project-defs").is_dir() && checkout.join("projects").is_dir())
        .then_some(checkout)
}

fn ensure_git_worktree(root: &Path) -> Result<(), String> {
    git_output(root, &["rev-parse", "--is-inside-work-tree"], 32)
        .and_then(|output| {
            if output.starts_with(b"true") {
                Ok(output)
            } else {
                Err("not a git worktree".to_owned())
            }
        })
        .map(|_| ())
}

/// The two paths of the rename `path` takes part in, under the same diff base.
/// Names come from Git's own NUL-delimited output, never from a pathspec.
fn rename_partner(root: &Path, base_args: &[String], path: &str) -> Option<(String, String)> {
    let mut args: Vec<&str> = base_args
        .iter()
        .map(String::as_str)
        .filter(|arg| !arg.starts_with("--unified=") && *arg != "--ignore-all-space")
        .collect();
    args.extend(["-M", "--name-status", "-z"]);
    let listed = git_output(root, &args, 4 * 1024 * 1024).ok()?;
    let mut fields = listed.split(|byte| *byte == 0);
    while let Some(status) = fields.next() {
        match status.first() {
            None => {}
            Some(b'R') => {
                let from = String::from_utf8(fields.next()?.to_vec()).ok()?;
                let to = String::from_utf8(fields.next()?.to_vec()).ok()?;
                if from == path || to == path {
                    return Some((from, to));
                }
            }
            Some(b'C') => {
                fields.next();
                fields.next();
            }
            Some(_) => {
                fields.next();
            }
        }
    }
    None
}

fn untracked_diff(root: &Path, relative: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let canonical_root = root.canonicalize().map_err(|error| error.to_string())?;
    let path = root.join(relative);
    let canonical_file = path
        .canonicalize()
        .map_err(|_| "file not found".to_owned())?;
    if !canonical_file.starts_with(canonical_root) || !canonical_file.is_file() {
        return Err("file not found".to_owned());
    }
    let file = File::open(canonical_file).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(limit as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    let display = relative.to_string_lossy().replace('\\', "/");
    let io = |error: std::io::Error| error.to_string();
    let mut output = Vec::new();
    writeln!(output, "diff --git a/{display} b/{display}").map_err(io)?;
    writeln!(output, "new file mode 100644").map_err(io)?;
    // Git's own rule: a NUL in the first 8000 bytes makes the file binary,
    // and a binary addition is one summary line, not an error.
    let text = if bytes.iter().take(8000).any(|byte| *byte == 0) {
        None
    } else {
        match std::str::from_utf8(&bytes) {
            Ok(text) => Some(text),
            // A read cut at the limit can split a character; drop that tail.
            Err(error) if error.error_len().is_none() => {
                std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()
            }
            Err(_) => None,
        }
    };
    let Some(text) = text else {
        writeln!(output, "Binary files /dev/null and b/{display} differ").map_err(io)?;
        return Ok(output);
    };
    if text.is_empty() {
        return Ok(output);
    }
    writeln!(output, "--- /dev/null").map_err(io)?;
    writeln!(output, "+++ b/{display}").map_err(io)?;
    writeln!(output, "@@ -0,0 +1,{} @@", text.lines().count()).map_err(io)?;
    for line in text.lines() {
        writeln!(output, "+{line}").map_err(io)?;
        if output.len() >= limit {
            break;
        }
    }
    if !text.ends_with('\n') && output.len() < limit {
        writeln!(output, "\\ No newline at end of file").map_err(io)?;
    }
    output.truncate(limit);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::{
        ChangeStatus, CodeProvider as _, DiffScope, GitRepositorySnapshot, GitTrackedReference,
        LocalCodeProvider, RawFileDocument, parse_numstat, preview_media_type,
    };
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cowboy-code-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status()
            .unwrap();
        Command::new("git")
            .args(["config", "user.email", "cowboy@example.invalid"])
            .current_dir(&dir)
            .status()
            .unwrap();
        Command::new("git")
            .args(["config", "user.name", "Cowboy Test"])
            .current_dir(&dir)
            .status()
            .unwrap();
        fs::write(dir.join("tracked.rs"), "fn old() {}\n").unwrap();
        Command::new("git")
            .args(["add", "."])
            .current_dir(&dir)
            .status()
            .unwrap();
        Command::new("git")
            .args(["commit", "-qm", "initial"])
            .current_dir(&dir)
            .status()
            .unwrap();
        dir
    }

    #[test]
    fn local_provider_lists_changes_and_builds_diffs() {
        let dir = scratch("changes");
        fs::write(dir.join("tracked.rs"), "fn new() {}\n").unwrap();
        fs::write(dir.join("new.txt"), "hello\n").unwrap();
        let provider = LocalCodeProvider::new(&dir);
        let changes = provider.changes(None).unwrap();
        assert_eq!(changes.revision, provider.manifest().unwrap().revision);
        assert!(
            provider
                .search("tracked", 20)
                .contains(&"tracked.rs".to_owned())
        );
        assert_eq!(changes.changes.len(), 2);
        assert!(changes.changes.iter().any(|change| {
            change.path == "tracked.rs"
                && change.status == ChangeStatus::Modified
                && !change.staged
                && change.unstaged
        }));
        assert!(changes.changes.iter().any(|change| {
            change.path == "new.txt"
                && change.status == ChangeStatus::Untracked
                && !change.staged
                && change.unstaged
        }));
        let tracked = provider
            .diff_snapshot("tracked.rs", 3, true, DiffScope::Combined, None)
            .unwrap();
        assert!(tracked.text.contains("-fn old() {}"));
        assert!(tracked.text.contains("+fn new() {}"));
        let untracked = provider
            .diff_snapshot("new.txt", 3, true, DiffScope::Unstaged, None)
            .unwrap();
        assert!(untracked.text.contains("+hello"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn committed_comparison_stops_at_head_and_counts_lines() {
        let dir = scratch("committed-comparison");
        Command::new("git")
            .args(["branch", "base"])
            .current_dir(&dir)
            .status()
            .unwrap();
        fs::write(dir.join("tracked.rs"), "fn committed() {}\nfn two() {}\n").unwrap();
        Command::new("git")
            .args(["commit", "-qam", "branch work"])
            .current_dir(&dir)
            .status()
            .unwrap();
        fs::write(dir.join("tracked.rs"), "fn dirty() {}\n").unwrap();
        fs::write(dir.join("untracked.txt"), "new\n").unwrap();
        let provider = LocalCodeProvider::new(&dir);

        let changes = provider.changes(Some("committed:refs/heads/base")).unwrap();
        assert!(changes.committed_comparisons);
        assert_eq!(changes.changes.len(), 1, "uncommitted files stay out");
        assert_eq!(changes.changes[0].path, "tracked.rs");
        let added = changes.changes[0].additions.unwrap();
        assert!(added >= 1, "counts the committed lines, got {added}");
        let diff = provider
            .diff_snapshot(
                "tracked.rs",
                3,
                true,
                DiffScope::Combined,
                Some("committed:refs/heads/base"),
            )
            .unwrap();
        assert!(diff.text.contains("fn two()"));
        assert!(!diff.text.contains("fn dirty()"));
        assert!(
            provider
                .diff_snapshot(
                    "untracked.txt",
                    3,
                    true,
                    DiffScope::Combined,
                    Some("committed:refs/heads/base"),
                )
                .unwrap()
                .text
                .is_empty()
        );

        let working = provider.changes(None).unwrap();
        let tracked = working
            .changes
            .iter()
            .find(|change| change.path == "tracked.rs")
            .unwrap();
        assert_eq!(tracked.deletions, Some(2));
        assert_eq!(tracked.additions, Some(1));
        assert!(provider.changes(Some("committed:refs/heads/gone")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn fetching_a_comparison_moves_only_review_refs() {
        let upstream = scratch("fetch-upstream");
        let clone = upstream.with_extension("clone");
        let _ = fs::remove_dir_all(&clone);
        Command::new("git")
            .args(["clone", "-q"])
            .arg(&upstream)
            .arg(&clone)
            .status()
            .unwrap();
        let reference = "refs/remotes/origin/HEAD";
        let branch = String::from_utf8(
            Command::new("git")
                .args(["rev-parse", "--abbrev-ref", "HEAD"])
                .current_dir(&upstream)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let tracked = format!("refs/remotes/origin/{}", branch.trim());
        let oid = |root: &std::path::Path, name: &str| {
            String::from_utf8(
                Command::new("git")
                    .args(["rev-parse", name])
                    .current_dir(root)
                    .output()
                    .unwrap()
                    .stdout,
            )
            .unwrap()
            .trim()
            .to_owned()
        };
        fs::write(upstream.join("tracked.rs"), "fn upstream() {}\n").unwrap();
        Command::new("git")
            .args(["commit", "-qam", "upstream moved"])
            .current_dir(&upstream)
            .status()
            .unwrap();
        let before = oid(&clone, &tracked);
        let provider = LocalCodeProvider::new(&clone);

        assert!(provider.fetch_comparison(reference).is_err());
        assert!(provider.fetch_comparison("refs/heads/nope").is_err());
        let fetched = provider.fetch_comparison(&tracked).unwrap();
        assert_eq!(fetched.oid, oid(&upstream, "HEAD"));
        assert!(fetched.fetched_at_ms.is_some());
        assert_eq!(oid(&clone, &tracked), before, "agent-visible refs stay put");

        // The target now counts what the fetched branch has and HEAD lacks.
        let target = provider
            .tracked_reference(tracked.clone(), "origin".to_owned())
            .unwrap();
        assert_eq!((target.ahead, target.behind), (0, 1));
        let changes = provider.changes(Some(&tracked)).unwrap();
        assert!(changes.changes.is_empty(), "the merge base has not moved");
        assert!(changes.fetched_at_ms.is_some());
        assert!(
            provider
                .fetch_comparison(&format!("committed:{tracked}"))
                .is_ok()
        );
        fs::remove_dir_all(upstream).unwrap();
        fs::remove_dir_all(clone).unwrap();
    }

    #[test]
    fn only_a_real_worktree_of_the_repository_is_admitted() {
        let repository = scratch("worktree-root");
        let root = fs::canonicalize(&repository).unwrap();
        let linked = root.with_extension("linked");
        let _ = fs::remove_dir_all(&linked);
        Command::new("git")
            .args(["worktree", "add", "-q", "--detach"])
            .arg(&linked)
            .current_dir(&root)
            .status()
            .unwrap();
        let other = fs::canonicalize(scratch("worktree-other")).unwrap();
        let nested = root.join("nested");
        fs::create_dir_all(&nested).unwrap();

        assert!(super::is_repository_worktree(&root, &linked));
        assert!(super::is_repository_worktree(&root, &root));
        let spelled = PathBuf::from(format!("{}/", linked.display()));
        assert!(
            !super::is_repository_worktree(&root, &spelled),
            "another spelling"
        );
        // A directory that points its own `.git` at a real worktree proves nothing.
        let forged = root.with_extension("forged");
        let _ = fs::remove_dir_all(&forged);
        fs::create_dir_all(&forged).unwrap();
        let pointer = fs::read_to_string(linked.join(".git")).unwrap();
        fs::write(forged.join(".git"), pointer).unwrap();
        assert!(
            !super::is_repository_worktree(&root, &forged),
            "a forged pointer"
        );
        fs::remove_dir_all(forged).unwrap();
        assert!(
            !super::is_repository_worktree(&root, &other),
            "another repository"
        );
        assert!(
            !super::is_repository_worktree(&root, &nested),
            "not a top level"
        );
        assert!(!super::is_repository_worktree(&root, &root.join("missing")));
        #[cfg(unix)]
        {
            let alias = root.with_extension("alias");
            let _ = fs::remove_file(&alias);
            std::os::unix::fs::symlink(&linked, &alias).unwrap();
            assert!(!super::is_repository_worktree(&root, &alias), "an alias");
            fs::remove_file(alias).unwrap();
        }
        fs::remove_dir_all(linked).unwrap();
        fs::remove_dir_all(other).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_session_branch_offers_where_the_session_started() {
        let dir = scratch("session-base");
        let git = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(&dir)
                .status()
                .unwrap();
        };
        git(&["update-ref", "refs/cowboy/session-bases/sess-1", "HEAD"]);
        let base = "refs/cowboy/session-bases/sess-1";
        let provider = LocalCodeProvider::new(&dir);
        let offered = |provider: &LocalCodeProvider| {
            provider
                .changes(None)
                .unwrap()
                .comparisons
                .iter()
                .any(|item| item.reference == base)
        };
        assert!(!offered(&provider), "another branch has no record");
        git(&["checkout", "-qb", "cowboy/sess-2"]);
        assert!(
            !offered(&provider),
            "another session's record is not this one"
        );
        git(&["checkout", "-qb", "cowboy/sess-1"]);
        assert!(offered(&provider));
        fs::write(dir.join("tracked.rs"), "fn since_start() {}\n").unwrap();
        git(&["commit", "-qam", "session work"]);
        let changes = provider.changes(Some(base)).unwrap();
        assert_eq!(changes.changes.len(), 1);
        assert_eq!(changes.changes[0].path, "tracked.rs");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn numstat_reads_renames_and_skips_binaries() {
        let counts = parse_numstat(b"3\t1\ta.rs\0-\t-\tb.png\x005\t0\t\0old.rs\0new.rs\0");
        assert_eq!(counts.get("a.rs"), Some(&(3, 1)));
        assert_eq!(counts.get("b.png"), None);
        assert_eq!(counts.get("new.rs"), Some(&(5, 0)));
        assert_eq!(counts.get("old.rs"), None);
    }

    #[test]
    fn branch_comparison_includes_commits_and_worktree_changes() {
        let dir = scratch("branch-comparison");
        Command::new("git")
            .args(["branch", "base"])
            .current_dir(&dir)
            .status()
            .unwrap();
        fs::write(dir.join("tracked.rs"), "fn committed() {}\n").unwrap();
        Command::new("git")
            .args(["commit", "-qam", "branch work"])
            .current_dir(&dir)
            .status()
            .unwrap();
        fs::write(dir.join("tracked.rs"), "fn committed() {}\nfn dirty() {}\n").unwrap();
        fs::write(dir.join("untracked.txt"), "new\n").unwrap();

        let provider = LocalCodeProvider::new(&dir);
        let changes = provider.changes(Some("refs/heads/base")).unwrap();
        assert_eq!(changes.comparison.as_deref(), Some("refs/heads/base"));
        assert!(
            changes
                .comparisons
                .iter()
                .any(|item| item.reference == "refs/heads/base")
        );
        assert!(changes.changes.iter().any(|change| {
            change.path == "tracked.rs" && change.status == ChangeStatus::Modified
        }));
        assert!(changes.changes.iter().any(|change| {
            change.path == "untracked.txt" && change.status == ChangeStatus::Untracked
        }));

        let diff = provider
            .diff_snapshot(
                "tracked.rs",
                3,
                true,
                DiffScope::Combined,
                Some("refs/heads/base"),
            )
            .unwrap();
        assert!(diff.text.contains("+fn committed() {}"));
        assert!(diff.text.contains("+fn dirty() {}"));
        assert!(provider.changes(Some("--all")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn repository_reports_the_change_target_of_its_worktree() {
        let dir = scratch("change-target");
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(&dir)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["branch", "-M", "main"]);
        git(&["checkout", "-qb", "feature"]);
        git(&["branch", "-q", "--set-upstream-to=main"]);
        fs::write(dir.join("tracked.rs"), "fn committed() {}\n").unwrap();
        git(&["commit", "-qam", "branch work"]);
        fs::write(dir.join("untracked.txt"), "new\n").unwrap();

        let provider = LocalCodeProvider::new(&dir);
        let repository = provider.repository(None).unwrap();
        let target = repository.target.clone().unwrap();
        assert_eq!(target.branch.as_deref(), Some("feature"));
        assert_eq!(target.head.as_deref(), Some(&*repository.commits[0].oid));
        assert_eq!(target.change_count, 1);
        let expected = GitTrackedReference {
            reference: "refs/heads/main".to_owned(),
            label: "main".to_owned(),
            ahead: 1,
            behind: 0,
        };
        assert_eq!(target.base, Some(expected.clone()));
        assert_eq!(target.upstream, Some(expected));

        // Later history pages do not repeat it, and an adapter that predates
        // the field still decodes.
        let later = provider
            .repository(Some(&repository.commits[0].oid))
            .unwrap();
        assert_eq!(later.target, None);
        let mut legacy = serde_json::to_value(&repository).unwrap();
        legacy.as_object_mut().unwrap().remove("target");
        let legacy: GitRepositorySnapshot = serde_json::from_value(legacy).unwrap();
        assert_eq!(legacy.target, None);

        git(&["checkout", "-q", "--detach"]);
        let detached = provider.repository(None).unwrap().target.unwrap();
        assert_eq!(detached.branch, None);
        assert_eq!(detached.upstream, None);
        assert_eq!(detached.base.unwrap().ahead, 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn change_fingerprints_follow_each_file_independently() {
        let dir = scratch("fingerprints");
        fs::write(dir.join("other.rs"), "fn other() {}\n").unwrap();
        Command::new("git")
            .args(["add", "other.rs"])
            .current_dir(&dir)
            .status()
            .unwrap();
        Command::new("git")
            .args(["commit", "-qm", "other"])
            .current_dir(&dir)
            .status()
            .unwrap();
        fs::write(dir.join("tracked.rs"), "fn edited() {}\n").unwrap();
        fs::write(dir.join("other.rs"), "fn other_edited() {}\n").unwrap();
        let provider = LocalCodeProvider::new(&dir);
        let fingerprints = || {
            provider
                .changes(None)
                .unwrap()
                .changes
                .into_iter()
                .map(|change| (change.path, change.fingerprint.unwrap()))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let first = fingerprints();
        assert_eq!(first, fingerprints(), "stable while nothing changes");
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(dir.join("tracked.rs"), "fn edited_again() {}\n").unwrap();
        let second = fingerprints();
        assert_ne!(first["tracked.rs"], second["tracked.rs"]);
        assert_eq!(first["other.rs"], second["other.rs"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn untracked_binary_and_edge_files_diff_like_git() {
        let dir = scratch("untracked-edges");
        let provider = LocalCodeProvider::new(&dir);
        let diff = |path: &str| {
            provider
                .diff_snapshot(path, 3, true, DiffScope::Combined, None)
                .unwrap()
        };
        fs::write(dir.join("icon.bin"), [0x89, b'P', b'N', b'G', 0, 1, 2]).unwrap();
        let binary = diff("icon.bin");
        assert!(
            binary
                .text
                .contains("Binary files /dev/null and b/icon.bin differ")
        );
        assert_eq!((binary.added, binary.removed), (0, 0));
        fs::write(dir.join("empty.txt"), "").unwrap();
        assert!(!diff("empty.txt").text.contains("@@"));
        fs::write(dir.join("tail.txt"), "one\ntwo").unwrap();
        let tail = diff("tail.txt");
        assert!(tail.text.ends_with("+two\n\\ No newline at end of file\n"));
        assert_eq!(tail.added, 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_renamed_file_diffs_as_a_rename_not_a_rewrite() {
        let dir = scratch("rename-diff");
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(&dir)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        let body: String = (0..40).map(|n| format!("line {n}\n")).collect();
        fs::write(dir.join("old.txt"), &body).unwrap();
        git(&["add", "old.txt"]);
        git(&["commit", "-qm", "old"]);
        git(&["mv", "old.txt", "new.txt"]);
        let provider = LocalCodeProvider::new(&dir);
        let staged = provider
            .diff_snapshot("new.txt", 3, true, DiffScope::Staged, None)
            .unwrap();
        assert!(
            staged.text.contains("rename from old.txt"),
            "{}",
            staged.text
        );
        assert_eq!((staged.added, staged.removed), (0, 0));
        fs::write(dir.join("new.txt"), format!("{body}line 40\n")).unwrap();
        for path in ["new.txt", "old.txt"] {
            let combined = provider
                .diff_snapshot(path, 3, true, DiffScope::Combined, None)
                .unwrap();
            assert!(
                combined.text.contains("rename to new.txt"),
                "{}",
                combined.text
            );
            assert_eq!((combined.added, combined.removed), (1, 0));
        }
        // A plain addition keeps its ordinary diff.
        fs::write(dir.join("fresh.txt"), "fresh\n").unwrap();
        git(&["add", "fresh.txt"]);
        let fresh = provider
            .diff_snapshot("fresh.txt", 3, true, DiffScope::Combined, None)
            .unwrap();
        assert!(fresh.text.contains("+fresh") && !fresh.text.contains("rename"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn repository_history_commit_detail_and_worktrees_are_read_only() {
        let dir = scratch("repository");
        fs::write(dir.join("tracked.rs"), "fn second() {}\n").unwrap();
        Command::new("git")
            .args(["add", "tracked.rs"])
            .current_dir(&dir)
            .status()
            .unwrap();
        Command::new("git")
            .args(["commit", "-qm", "second commit"])
            .current_dir(&dir)
            .status()
            .unwrap();
        let linked = dir.with_extension("linked");
        let _ = fs::remove_dir_all(&linked);
        Command::new("git")
            .args([
                "worktree",
                "add",
                "--detach",
                linked.to_str().unwrap(),
                "HEAD~1",
            ])
            .current_dir(&dir)
            .status()
            .unwrap();

        let provider = LocalCodeProvider::new(&dir);
        let repository = provider.repository(None).unwrap();
        assert_eq!(repository.commits[0].subject, "second commit");
        assert!(repository.commits[0].parents.len() == 1);
        assert_eq!(repository.worktrees.len(), 2);
        assert!(repository.worktrees.iter().any(|worktree| worktree.current));
        assert!(repository.worktrees.iter().any(|worktree| {
            worktree.path == linked.display().to_string() && worktree.detached
        }));

        let commit = provider.commit(&repository.commits[0].oid).unwrap();
        assert!(commit.message.starts_with("second commit"));
        assert_eq!(commit.files.len(), 1);
        assert_eq!(commit.files[0].path, "tracked.rs");
        let diff = provider
            .commit_diff(&repository.commits[0].oid, "tracked.rs")
            .unwrap();
        assert!(diff.text.contains("-fn old() {}"));
        assert!(diff.text.contains("+fn second() {}"));
        assert!(provider.commit("--all").is_err());
        assert!(
            provider
                .commit_diff(&repository.commits[0].oid, "../tracked.rs")
                .is_err()
        );

        for index in 0..3 {
            fs::write(dir.join("tracked.rs"), format!("fn n{index}() {{}}\n")).unwrap();
            Command::new("git")
                .args(["commit", "-qam", &format!("page {index}")])
                .current_dir(&dir)
                .status()
                .unwrap();
        }
        let first = provider.history_page(None, 2).unwrap();
        assert_eq!(first.commits.len(), 2);
        assert!(first.history_truncated);
        let second = provider
            .history_page(Some(&first.commits[1].oid), 2)
            .unwrap();
        assert!(second.commits.iter().all(|commit| {
            commit.oid != first.commits[0].oid && commit.oid != first.commits[1].oid
        }));
        assert!(!second.commits.is_empty());

        Command::new("git")
            .args(["worktree", "remove", "--force", linked.to_str().unwrap()])
            .current_dir(&dir)
            .status()
            .unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn manifest_revision_changes_with_visible_worktree_state() {
        let dir = scratch("manifest");
        let provider = LocalCodeProvider::new(&dir);
        let clean = provider.manifest().unwrap();
        assert_eq!(clean.provider, "local");
        assert!(clean.head.is_some());
        assert_eq!(clean.project, "cowboy-code-manifest");
        assert!(clean.branch.is_some());
        assert_eq!(clean.worktree, None);
        assert_eq!(clean.change_count, 0);
        fs::write(dir.join("tracked.rs"), "fn changed() {}\n").unwrap();
        let changed = provider.manifest().unwrap();
        assert_ne!(clean.revision, changed.revision);
        assert_eq!(changed.change_count, 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn partial_changes_keep_staged_and_unstaged_views_separate() {
        let dir = scratch("partial");
        fs::write(dir.join("tracked.rs"), "fn staged() {}\n").unwrap();
        Command::new("git")
            .args(["add", "tracked.rs"])
            .current_dir(&dir)
            .status()
            .unwrap();
        fs::write(dir.join("tracked.rs"), "fn unstaged() {}\n").unwrap();

        let provider = LocalCodeProvider::new(&dir);
        let change = provider.changes(None).unwrap().changes.remove(0);
        assert!(change.staged);
        assert!(change.unstaged);

        let staged = provider
            .diff_snapshot("tracked.rs", 3, true, DiffScope::Staged, None)
            .unwrap();
        assert!(staged.text.contains("+fn staged() {}"));
        assert!(!staged.text.contains("unstaged"));

        let unstaged = provider
            .diff_snapshot("tracked.rs", 3, true, DiffScope::Unstaged, None)
            .unwrap();
        assert!(unstaged.text.contains("-fn staged() {}"));
        assert!(unstaged.text.contains("+fn unstaged() {}"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_reads_are_bounded_to_the_worktree() {
        let dir = scratch("files");
        let provider = LocalCodeProvider::new(&dir);
        assert_eq!(provider.file("tracked.rs").unwrap().text, "fn old() {}\n");
        assert!(provider.file("").is_err());
        assert!(provider.file("../secret").is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn directory_accepts_empty_path_as_worktree_root() {
        let dir = scratch("directory-root");
        let provider = LocalCodeProvider::new(&dir);
        let root = provider.directory("", 100).unwrap();

        assert!(root.entries.iter().any(|entry| entry.name == "tracked.rs"));
        assert!(provider.directory(".", 100).is_err());
        assert!(provider.directory("../", 100).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn aggregate_worktrees_project_registered_checkouts_into_code_tree() {
        let dir = scratch("aggregate-projects");
        fs::create_dir_all(dir.join("project-defs/external")).unwrap();
        fs::create_dir_all(dir.join("projects/tracked")).unwrap();
        fs::write(
            dir.join("project-defs/external/project.toml"),
            "name = \"external\"\n",
        )
        .unwrap();
        fs::write(dir.join("projects/tracked/README.md"), "tracked\n").unwrap();
        fs::write(dir.join(".gitignore"), "/projects/*\n").unwrap();
        Command::new("git")
            .args([
                "add",
                "-f",
                ".gitignore",
                "project-defs/external/project.toml",
                "projects/tracked/README.md",
            ])
            .current_dir(&dir)
            .status()
            .unwrap();
        Command::new("git")
            .args(["commit", "-qm", "add aggregate layout"])
            .current_dir(&dir)
            .status()
            .unwrap();
        fs::create_dir_all(dir.join("projects/external/src")).unwrap();
        fs::write(
            dir.join("projects/external/src/lib.rs"),
            "pub fn projected() {}\n",
        )
        .unwrap();
        fs::create_dir_all(dir.join("projects/external/src/nested")).unwrap();
        fs::write(
            dir.join("projects/external/src/nested/lib.rs"),
            "pub fn nested() {}\n",
        )
        .unwrap();
        let linked = dir.with_extension("aggregate-linked");
        let _ = fs::remove_dir_all(&linked);
        Command::new("git")
            .args([
                "worktree",
                "add",
                "--detach",
                linked.to_str().unwrap(),
                "HEAD",
            ])
            .current_dir(&dir)
            .status()
            .unwrap();

        let provider = LocalCodeProvider::new(&linked);
        let projects = provider.directory("projects", 100).unwrap();
        assert!(projects.entries.iter().any(|entry| entry.name == "tracked"));
        assert!(
            projects
                .entries
                .iter()
                .any(|entry| entry.name == "external")
        );
        let external = provider.directory("projects/external", 100).unwrap();
        assert_eq!(external.entries[0].path, "projects/external/src");
        let external_src = provider.directory("projects/external/src", 100).unwrap();
        assert_eq!(external_src.entries[0].path, "projects/external/src/nested");
        let external_nested = provider
            .directory("projects/external/src/nested", 100)
            .unwrap();
        assert_eq!(
            external_nested.entries[0].path,
            "projects/external/src/nested/lib.rs"
        );
        assert_eq!(
            provider.file("projects/external/src/lib.rs").unwrap().text,
            "pub fn projected() {}\n"
        );
        assert!(provider.file("projects/unregistered/secret").is_err());
        let (worktree, inner) = provider
            .language_buffer_key("projects/external/src/lib.rs")
            .expect("projected files should lease against the registered checkout");
        assert_eq!(
            worktree,
            dir.join("projects/external").canonicalize().unwrap()
        );
        assert_eq!(inner, PathBuf::from("src/lib.rs"));
        assert!(
            provider
                .language_buffer_key("projects/unregistered/secret")
                .is_none()
        );

        Command::new("git")
            .args(["worktree", "remove", "--force", linked.to_str().unwrap()])
            .current_dir(&dir)
            .status()
            .unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn preview_media_type_covers_review_image_and_svg_paths() {
        assert_eq!(preview_media_type("logos/heimdall.png"), Some("image/png"));
        assert_eq!(preview_media_type("icon.SVG"), Some("image/svg+xml"));
        assert_eq!(preview_media_type("photo.JPEG"), Some("image/jpeg"));
        assert_eq!(preview_media_type("diagram.mmd"), None);
        assert_eq!(preview_media_type("main.rs"), None);
    }

    #[test]
    fn file_raw_serves_previewable_bytes_and_rejects_text() {
        let dir = scratch("file-raw");
        fs::write(dir.join("mark.png"), [0x89, b'P', b'N', b'G', 0, 1, 2]).unwrap();
        fs::write(dir.join("note.md"), "# hi\n").unwrap();
        let provider = LocalCodeProvider::new(&dir);
        let raw = provider.file_raw("mark.png").unwrap();
        assert_eq!(raw.media_type, "image/png");
        assert_eq!(raw.bytes[1], b'P');
        assert_eq!(
            provider.file_raw("note.md").unwrap_err(),
            "file is not a previewable media type"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_raw_adapter_json_encodes_bytes_as_base64() {
        let raw = RawFileDocument {
            path: "mark.png".to_owned(),
            revision: "abc".to_owned(),
            media_type: "image/png".to_owned(),
            bytes: vec![0x89, b'P', b'N', b'G'],
            size: 4,
        };
        let value = serde_json::to_value(&raw).unwrap();
        assert_eq!(value["bytes"], "iVBORw==");
        let decoded = serde_json::from_value::<RawFileDocument>(value).unwrap();
        assert_eq!(decoded.bytes, raw.bytes);
    }

    #[test]
    fn large_files_page_on_lines_and_reject_changed_snapshots() {
        let dir = scratch("large-file");
        let content: String = (0..40_000)
            .map(|index| format!("line {index:05}\n"))
            .collect();
        fs::write(dir.join("large.txt"), &content).unwrap();
        let provider = LocalCodeProvider::new(&dir);
        let first = provider.file("large.txt").unwrap();
        assert!(first.text.ends_with('\n'));
        let cursor = first.next_cursor.clone().expect("second page");
        let second = provider.file_page("large.txt", Some(&cursor)).unwrap();
        assert!(second.text.ends_with('\n'));
        assert_ne!(first.text, second.text);

        fs::write(dir.join("large.txt"), format!("{content}changed\n")).unwrap();
        assert_eq!(
            provider.file_page("large.txt", Some(&cursor)).unwrap_err(),
            "file snapshot changed"
        );
        fs::remove_dir_all(dir).unwrap();
    }
}

mod git_parse;
use git_parse::*;
