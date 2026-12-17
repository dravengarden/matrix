//! Machine-local preparation of isolated Git worktrees for Cowboy sessions.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::Read as _;
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

mod fork;
mod git_transport;
pub mod reclaim;
mod refs;
mod storage;

use fork::{copy_fork_state, resolve_fork_base};
use git_transport::{GIT_TIMEOUT, git_command, git_output, git_remote_output};
pub use refs::{
    canonical_session_base_ref, canonical_session_branch, canonical_session_branch_ref,
    is_session_branch_for, is_session_branch_ref_for, legacy_session_base_ref,
    legacy_session_branch, legacy_session_branch_ref,
};
pub use storage::WorkspaceStorage;

pub const CANONICAL_SESSION_BRANCH_PREFIX: &str = "matrix/";
pub const LEGACY_SESSION_BRANCH_PREFIX: &str = "cowboy/";
pub const CANONICAL_SESSION_BASE_REF_PREFIX: &str = "refs/matrix/session-bases/";
pub const LEGACY_SESSION_BASE_REF_PREFIX: &str = "refs/cowboy/session-bases/";

const CARGO_CACHE_TAG_SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";
const MAX_CARGO_CACHE_TAG_BYTES: u64 = 8192;
const MAX_CLEANUP_DIRECTORIES: usize = 100_000;
const MAX_CLEANUP_TARGETS: usize = 128;
/// Wall-clock budget of one cleanup pass's read-only scan. The scan keeps no
/// progress between passes, so a short budget could stop a very large tree from
/// ever being scanned; this only bounds how long one pass can hold its caller.
const CLEANUP_SCAN_BUDGET: Duration = Duration::from_secs(300);
/// Wall-clock budget of one pass's removal phase. Progress persists in the retry
/// plan and in the directory itself, so an expired pass is retried and continues.
const CLEANUP_REMOVAL_BUDGET: Duration = Duration::from_secs(30);
#[cfg(target_os = "linux")]
const MAX_CLEANUP_CONTENT_DEPTH: usize = 64;
#[cfg(target_os = "linux")]
const MAX_CLEANUP_CONTENT_ENTRIES: usize = 1_000_000;

/// Where a Machine keeps session worktrees. New sessions use a matching
/// source/storage route, otherwise `primary`. After a root move, sessions in the
/// previous default stay there until they are deleted: Cowboy never moves a
/// live checkout, so the previous root remains trusted and is still used for
/// those session IDs.
#[derive(Clone, Debug)]
pub struct WorktreeRoots {
    primary: PathBuf,
    legacy: Option<PathBuf>,
    storage: Vec<WorkspaceStorage>,
}

impl From<PathBuf> for WorktreeRoots {
    fn from(root: PathBuf) -> Self {
        Self::single(root)
    }
}

impl WorktreeRoots {
    pub fn single(root: PathBuf) -> Self {
        Self {
            primary: root,
            legacy: None,
            storage: Vec::new(),
        }
    }

    /// `legacy` is the previous default; it is ignored when it is `primary`.
    pub fn moved(primary: PathBuf, legacy: PathBuf) -> Self {
        let legacy = (legacy != primary).then_some(legacy);
        Self {
            primary,
            legacy,
            storage: Vec::new(),
        }
    }

    pub fn primary(&self) -> &Path {
        &self.primary
    }

    pub fn all(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(self.primary.as_path())
            .chain(self.legacy.as_deref())
            .chain(self.storage.iter().map(WorkspaceStorage::worktrees))
    }

    /// Roots that also hold checkouts of other projects than `source`.
    pub fn others(&self, source: Option<&Path>) -> impl Iterator<Item = &Path> {
        std::iter::once(self.primary.as_path())
            .chain(self.legacy.as_deref())
            .chain(
                self.storage
                    .iter()
                    .filter(move |route| source.is_none_or(|source| !route.serves(source)))
                    .map(WorkspaceStorage::worktrees),
            )
    }

    /// Host-owned path wiring, validated before accepting sessions. The host
    /// creates each storage root; Cowboy must never recreate a missing disk.
    pub fn with_storage(mut self, storage: Vec<WorkspaceStorage>) -> Result<Self> {
        storage::validate_routes(&storage, self.all())?;
        for route in &storage {
            route.prepare_worktrees()?;
        }
        self.storage = storage;
        Ok(self)
    }

    /// Keep existing checkouts where they are; route only new session IDs.
    pub fn for_source(&self, session_id: &str, source: &Path) -> Result<&Path> {
        validate_session_id(session_id)?;
        if let Some(root) = self.existing_session(session_id) {
            if let Some(route) = self.storage.iter().find(|route| route.worktrees() == root) {
                route.prepare_worktrees()?;
            }
            return Ok(root);
        }
        match storage::select(&self.storage, source)? {
            Some(route) => {
                route.prepare_worktrees()?;
                Ok(route.worktrees())
            }
            None => Ok(&self.primary),
        }
    }

    /// Fixed cache variables only; never change Provider credentials or homes.
    pub fn storage_environment(
        &self,
        cwd: &Path,
    ) -> Result<std::collections::BTreeMap<String, String>> {
        storage::select(&self.storage, cwd)?.map_or_else(
            || Ok(std::collections::BTreeMap::new()),
            WorkspaceStorage::environment,
        )
    }

    pub fn storage_environment_names(&self) -> impl Iterator<Item = &'static str> {
        self.storage
            .first()
            .into_iter()
            .flat_map(|_| storage::ENVIRONMENT_NAMES)
    }

    fn existing_session(&self, session_id: &str) -> Option<&Path> {
        // Legacy precedence preserves the root-move contract. A compatibility
        // symlink is not an owned checkout; its actual configured root is.
        self.legacy
            .as_deref()
            .into_iter()
            .chain(std::iter::once(self.primary.as_path()))
            .chain(self.storage.iter().map(WorkspaceStorage::worktrees))
            .find(|root| {
                std::fs::symlink_metadata(root.join(session_id))
                    .is_ok_and(|metadata| metadata.is_dir())
            })
    }

    /// Locate an existing checkout for access and cleanup. Unknown or invalid
    /// IDs fall back to primary; preparation uses `for_source` to route new IDs.
    pub fn for_session(&self, session_id: &str) -> &Path {
        if validate_session_id(session_id).is_ok() {
            self.existing_session(session_id).unwrap_or(&self.primary)
        } else {
            &self.primary
        }
    }

    /// A transient storage failure must not be mistaken for deletion of the
    /// original directory. Resume callers preserve the durable continuation
    /// on these ordinary I/O/admission errors.
    pub fn for_cleanup(&self, session_id: &str) -> Result<&Path> {
        validate_session_id(session_id)?;
        for route in &self.storage {
            route.validate_root()?;
        }
        for root in self
            .legacy
            .as_deref()
            .into_iter()
            .chain(std::iter::once(self.primary.as_path()))
            .chain(self.storage.iter().map(WorkspaceStorage::worktrees))
        {
            match std::fs::symlink_metadata(root.join(session_id)) {
                Ok(metadata) if metadata.is_dir() => return Ok(root),
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error).context("locating cleanup worktree"),
            }
        }
        Ok(&self.primary)
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct PrepareWorkspaceRequest {
    pub root: String,
    pub session_id: String,
    #[serde(default)]
    pub base_session_id: Option<String>,
    #[serde(default)]
    pub include_uncommitted: Option<bool>,
    /// Base worktree resolved by the caller from `base_session_id`.
    #[serde(skip)]
    pub base_worktree: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedWorkspace {
    pub path: String,
    pub source_path: String,
    pub revision: Option<String>,
    pub upstream_ref: Option<String>,
    pub isolated: bool,
    pub created: bool,
}

/// Prepare or reuse the checkout owned by one Cowboy session.
///
/// Repositories without remotes use committed HEAD. Remote-backed roots fail
/// closed when their remote default branch cannot be fetched. Non-Git roots
/// remain shared because Git cannot isolate them.
pub async fn prepare(
    request: PrepareWorkspaceRequest,
    worktree_root: &Path,
) -> Result<PreparedWorkspace> {
    validate_session_id(&request.session_id)?;
    if let Some(base) = &request.base_session_id {
        validate_session_id(base)?;
        if *base == request.session_id || request.base_worktree.is_none() {
            bail!("invalid fork base session {base:?}");
        }
    }
    let _session_lock = acquire_session_lock(worktree_root, &request.session_id).await?;
    let fork_marker = worktree_root.join(".forks").join(&request.session_id);
    if tokio::fs::try_exists(&fork_marker).await? {
        // A worktree or branch alone does not prove its copied state is complete.
        bail!(
            "copying the fork's source files was interrupted; delete this session and fork again"
        );
    }
    let source = PathBuf::from(&request.root)
        .canonicalize()
        .with_context(|| format!("canonicalizing session workspace {:?}", request.root))?;
    if !source.is_dir() {
        bail!("session workspace is not a directory: {}", source.display());
    }

    let Some(repository) = git_maybe(&source, ["rev-parse", "--show-toplevel"]).await? else {
        return Ok(PreparedWorkspace {
            path: source.display().to_string(),
            source_path: source.display().to_string(),
            revision: None,
            upstream_ref: None,
            isolated: false,
            created: false,
        });
    };
    let repository = PathBuf::from(repository)
        .canonicalize()
        .with_context(|| format!("canonicalizing Git repository for {}", source.display()))?;
    let relative_path = source
        .strip_prefix(&repository)
        .with_context(|| {
            format!(
                "selected workspace {} is outside Git repository {}",
                source.display(),
                repository.display()
            )
        })?
        .to_path_buf();
    let destination = worktree_root.join(&request.session_id);
    let session_branch = canonical_session_branch(&request.session_id);
    git_output(
        &repository,
        ["check-ref-format", "--branch", session_branch.as_str()],
    )
    .await
    .context("validating session branch")?;

    if tokio::fs::try_exists(&destination).await? {
        return reuse_existing(
            &repository,
            &source,
            &relative_path,
            &destination,
            &request.session_id,
        )
        .await;
    }

    colocated::create_worktree(
        request,
        worktree_root,
        fork_marker,
        source,
        repository,
        relative_path,
        destination,
    )
    .await
}

pub mod colocated;

async fn acquire_session_lock(worktree_root: &Path, session_id: &str) -> Result<File> {
    let lock_path = worktree_root.join(".locks").join(session_id);
    tokio::task::spawn_blocking(move || {
        let parent = lock_path
            .parent()
            .context("session lock path has no parent")?;
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating session lock directory {}", parent.display()))?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .with_context(|| format!("opening session lock {}", lock_path.display()))?;
        file.lock()
            .with_context(|| format!("locking session preparation {}", lock_path.display()))?;
        Ok::<_, anyhow::Error>(file)
    })
    .await
    .context("joining session lock acquisition")?
}

async fn remove_stale_destination_registration(
    repository: &Path,
    destination: &Path,
) -> Result<()> {
    if tokio::fs::try_exists(destination).await? {
        bail!(
            "session worktree {} appeared while it was being prepared; retry to reuse it",
            destination.display()
        );
    }
    let listed = git_output(repository, ["worktree", "list", "--porcelain", "-z"])
        .await
        .context("listing registered Git worktrees")?;
    let registered = listed.split('\0').any(|field| {
        field
            .strip_prefix("worktree ")
            .is_some_and(|path| Path::new(path) == destination)
    });
    if !registered {
        return Ok(());
    }
    if tokio::fs::try_exists(destination).await? {
        bail!(
            "session worktree {} reappeared before stale registration cleanup; retry to reuse it",
            destination.display()
        );
    }
    git_output(
        repository,
        [
            OsStr::new("worktree"),
            OsStr::new("remove"),
            OsStr::new("--force"),
            destination.as_os_str(),
        ],
    )
    .await
    .with_context(|| {
        format!(
            "removing stale Git registration for missing session worktree {}",
            destination.display()
        )
    })?;
    Ok(())
}

async fn cleanup_failed_creation(
    repository: &Path,
    destination: &Path,
    base_ref: &str,
    session_branch_ref: &str,
    remove_base_ref: bool,
    remove_session_branch: bool,
) {
    let _ = git_command(
        repository,
        [
            OsStr::new("worktree"),
            OsStr::new("remove"),
            OsStr::new("--force"),
            destination.as_os_str(),
        ],
    )
    .await;
    if tokio::fs::try_exists(destination).await.unwrap_or(false) {
        let _ = tokio::fs::remove_dir_all(destination).await;
    }
    if remove_base_ref {
        let _ = git_command(repository, ["update-ref", "-d", base_ref]).await;
    }
    if remove_session_branch {
        let _ = git_command(repository, ["update-ref", "-d", session_branch_ref]).await;
    }
}

async fn reuse_existing(
    repository: &Path,
    source: &Path,
    relative_path: &Path,
    destination: &Path,
    session_id: &str,
) -> Result<PreparedWorkspace> {
    let metadata =
        std::fs::symlink_metadata(destination).context("reading existing session worktree")?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!(
            "existing session worktree is not a real directory: {}",
            destination.display()
        );
    }
    let checkout = destination
        .canonicalize()
        .with_context(|| format!("canonicalizing existing worktree {}", destination.display()))?;
    let managed_root = destination
        .parent()
        .context("session worktree has no parent")?
        .canonicalize()?;
    if checkout.parent() != Some(managed_root.as_path()) {
        bail!(
            "existing session worktree is outside managed root: {}",
            checkout.display()
        );
    }
    let source_common = reclaim::common_dir(repository).await?;
    let destination_common = reclaim::common_dir(&checkout).await?;
    if source_common != destination_common {
        bail!(
            "existing session path {} belongs to another repository",
            checkout.display()
        );
    }
    let path = checkout
        .join(relative_path)
        .canonicalize()
        .context("canonicalizing selected workspace in existing worktree")?;
    if !path.starts_with(&checkout) {
        bail!(
            "selected workspace escapes existing session worktree {}",
            checkout.display()
        );
    }
    if current_branch(&checkout).await?.is_none() {
        refs::attach_detached_session_branch(repository, &checkout, session_id).await?;
    } else {
        refs::ensure_no_conflicting_dual_branch(repository, session_id).await?;
    }
    let revision = git_output(&checkout, ["rev-parse", "HEAD^{commit}"]).await?;
    Ok(PreparedWorkspace {
        path: path.display().to_string(),
        source_path: source.display().to_string(),
        revision: Some(revision),
        upstream_ref: None,
        isolated: true,
        created: false,
    })
}

/// Original directory object observed when terminal deletion was accepted.
/// Keeping the handle prevents inode reuse while asynchronous cleanup waits.
#[derive(Clone)]
pub struct CleanupWorkspace {
    worktree_root: PathBuf,
    session_id: String,
    cwd: PathBuf,
    directory: Arc<File>,
    cleanup_plan: Arc<parking_lot::Mutex<Option<CleanupPlan>>>,
    /// Deadline of the phase the current pass is in; `None` outside a pass.
    pass_deadline: Arc<parking_lot::Mutex<Option<std::time::Instant>>>,
    removal_budget: Duration,
    scan_budget: Duration,
}

/// A cleanup pass used up its time budget at a point where stopping is safe. This
/// is an ordinary retryable failure, not a change of the observed root or target:
/// nothing was rolled back, and a retry continues from what is already removed.
#[derive(Debug)]
pub struct CleanupDeadlineExceeded;

impl std::fmt::Display for CleanupDeadlineExceeded {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("cleanup pass used its time budget; retrying with its progress kept")
    }
}

impl std::error::Error for CleanupDeadlineExceeded {}

#[derive(Debug)]
pub struct CleanupRootChanged;

impl std::fmt::Display for CleanupRootChanged {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("original cleanup worktree directory was replaced or removed")
    }
}

impl std::error::Error for CleanupRootChanged {}

impl CleanupWorkspace {
    /// Test seam for a pass whose removal budget is already spent.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_removal_budget(mut self, budget: Duration) -> Self {
        self.removal_budget = budget;
        self
    }

    fn start_phase(&self, budget: Duration) {
        *self.pass_deadline.lock() = Some(std::time::Instant::now() + budget);
    }

    fn end_pass(&self) {
        *self.pass_deadline.lock() = None;
    }

    /// Checked only between bounded steps (a directory, a content entry, a target),
    /// never inside marker finalization. A syscall that never returns is not
    /// interrupted by this: it bounds long walks, not a hung filesystem.
    fn check_budget(&self) -> Result<()> {
        match *self.pass_deadline.lock() {
            Some(deadline) if std::time::Instant::now() >= deadline => {
                Err(CleanupDeadlineExceeded.into())
            }
            _ => Ok(()),
        }
    }

    fn access_root(&self, logical_root: &Path) -> PathBuf {
        directory_access_root(&self.directory, logical_root)
    }

    fn verify(&self) -> Result<()> {
        let path = self.worktree_root.join(&self.session_id);
        let current = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Err(CleanupRootChanged.into());
            }
            Err(error) => return Err(error.into()),
        };
        let original = self.directory.metadata()?;
        if !current.is_dir()
            || current.file_type().is_symlink()
            || current.dev() != original.dev()
            || current.ino() != original.ino()
        {
            return Err(CleanupRootChanged.into());
        }
        Ok(())
    }
}

fn directory_access_root(directory: &File, logical_root: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        let _ = logical_root;
        PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = directory;
        logical_root.to_owned()
    }
}

#[derive(Debug)]
pub struct CleanupTargetChanged;

impl std::fmt::Display for CleanupTargetChanged {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("observed Cargo cleanup directory or its markers changed")
    }
}

impl std::error::Error for CleanupTargetChanged {}

/// Bounded process-local observations shared by cleanup retries.
struct CleanupPlan {
    targets: Vec<CleanupTarget>,
    completed: Vec<PathBuf>,
    #[cfg(target_os = "linux")]
    finalization: Option<CleanupFinalization>,
}

impl CleanupPlan {
    fn new(mut targets: Vec<CleanupTarget>) -> Self {
        targets.sort_by_key(|target| std::cmp::Reverse(target.path.components().count()));
        Self {
            targets,
            completed: Vec::new(),
            #[cfg(target_os = "linux")]
            finalization: None,
        }
    }
}

struct CleanupTarget {
    path: PathBuf,
    directory: File,
}

impl CleanupTarget {
    fn verify(&self, workspace: &CleanupWorkspace) -> Result<()> {
        workspace.verify()?;
        let current = match std::fs::symlink_metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Err(CleanupTargetChanged.into());
            }
            Err(error) => return Err(error.into()),
        };
        let original = self.directory.metadata()?;
        if !current.is_dir()
            || current.file_type().is_symlink()
            || current.dev() != original.dev()
            || current.ino() != original.ino()
        {
            return Err(CleanupTargetChanged.into());
        }
        Ok(())
    }
}

/// Capture the original directory before waiting for the stopped worker to exit.
pub fn capture_cleanup_workspace(
    worktree_root: &Path,
    session_id: &str,
    cwd: &Path,
) -> Result<CleanupWorkspace> {
    validate_session_id(session_id)?;
    let worktree_root = std::path::absolute(worktree_root)?;
    let cwd = std::path::absolute(cwd)?;
    validated_cleanup_root(&worktree_root, session_id, &cwd)?;
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(worktree_root.join(session_id))?;
    let workspace = CleanupWorkspace {
        worktree_root,
        session_id: session_id.to_owned(),
        cwd,
        directory: Arc::new(directory),
        cleanup_plan: Arc::new(parking_lot::Mutex::new(None)),
        pass_deadline: Arc::new(parking_lot::Mutex::new(None)),
        removal_budget: CLEANUP_REMOVAL_BUDGET,
        scan_budget: CLEANUP_SCAN_BUDGET,
    };
    workspace.verify()?;
    Ok(workspace)
}

/// Storage identity of a Session worktree root object. Equality shows that two
/// observations named the same directory object; it is not a grant, and device
/// numbers may legitimately change across a reboot (a refusal, never a match).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootIdentity {
    pub dev: u64,
    pub ino: u64,
    pub birth_secs: i64,
    pub birth_nanos: u32,
}

impl CleanupWorkspace {
    /// Identity of the retained directory object. Inode numbers are reused as
    /// soon as a directory is recreated, so a root that cannot report its
    /// creation time has no durable identity.
    pub fn root_identity(&self) -> Result<RootIdentity> {
        let metadata = self.directory.metadata()?;
        let born = metadata
            .created()
            .context("worktree root creation time is unavailable")?
            .duration_since(std::time::UNIX_EPOCH)
            .context("worktree root creation time precedes the Unix epoch")?;
        Ok(RootIdentity {
            dev: metadata.dev(),
            ino: metadata.ino(),
            birth_secs: i64::try_from(born.as_secs())?,
            birth_nanos: born.subsec_nanos(),
        })
    }
}

/// Re-observe the root of a previously accepted terminal deletion after a
/// Machine restart. Only the object recorded at deletion time is admitted: a
/// missing, linked, nondirectory or recreated root is `CleanupRootChanged` and
/// has no effects. Nothing but the root is carried over; the caller still scans
/// for Cargo targets from scratch exactly as for a first invocation.
pub fn resume_cleanup_workspace(
    worktree_root: &Path,
    session_id: &str,
    expected: &RootIdentity,
) -> Result<CleanupWorkspace> {
    validate_session_id(session_id)?;
    let worktree_root = std::path::absolute(worktree_root)?;
    let root = worktree_root.join(session_id);
    match std::fs::symlink_metadata(&root) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => return Err(CleanupRootChanged.into()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(CleanupRootChanged.into());
        }
        Err(error) => return Err(error.into()),
    }
    let workspace = capture_cleanup_workspace(&worktree_root, session_id, &root)?;
    if workspace.root_identity().ok().as_ref() != Some(expected) {
        return Err(CleanupRootChanged.into());
    }
    Ok(workspace)
}

/// Clear Cargo build directory contents from a permanently stopped session worktree.
///
/// The Git worktree and every source file remain intact. A directory is eligible
/// only when it is named `target`, carries both Cargo cache markers, and stays
/// within the exact Machine-owned worktree for `session_id`. Keep the directory
/// itself: its pathname cannot be atomically verified and unlinked.
pub async fn cleanup_build_artifacts(workspace: &CleanupWorkspace) -> Result<Vec<PathBuf>> {
    let workspace = workspace.clone();
    tokio::task::spawn_blocking(move || cleanup_build_artifacts_sync(&workspace))
        .await
        .context("joining session build-artifact cleanup")?
}

fn validated_cleanup_root(worktree_root: &Path, session_id: &str, cwd: &Path) -> Result<PathBuf> {
    let managed_root = worktree_root
        .canonicalize()
        .with_context(|| format!("canonicalizing worktree root {}", worktree_root.display()))?;
    let session_path = worktree_root.join(session_id);
    let metadata = std::fs::symlink_metadata(&session_path)
        .with_context(|| format!("reading session worktree {}", session_path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        bail!(
            "session worktree is not a real directory: {}",
            session_path.display()
        );
    }
    let session_root = session_path
        .canonicalize()
        .with_context(|| format!("canonicalizing session worktree {}", session_path.display()))?;
    if session_root.parent() != Some(managed_root.as_path()) {
        bail!(
            "session worktree {} is outside managed root {}",
            session_root.display(),
            managed_root.display()
        );
    }
    let canonical_cwd = cwd
        .canonicalize()
        .with_context(|| format!("canonicalizing stopped session cwd {}", cwd.display()))?;
    if !canonical_cwd.starts_with(&session_root) {
        bail!(
            "stopped session cwd {} is outside its worktree {}",
            canonical_cwd.display(),
            session_root.display()
        );
    }
    Ok(session_root)
}

fn cleanup_build_artifacts_sync(workspace: &CleanupWorkspace) -> Result<Vec<PathBuf>> {
    cleanup_build_artifacts_sync_with_hook(workspace, &|_| Ok(()))
}

fn cleanup_build_artifacts_sync_with_hook(
    workspace: &CleanupWorkspace,
    before_child_remove: &impl Fn(&Path) -> Result<()>,
) -> Result<Vec<PathBuf>> {
    // Serialize cloned callers; a failed scan admits no plan or cleanup effects.
    let mut retained_plan = workspace.cleanup_plan.lock();
    let outcome = (|| {
        workspace.verify()?;
        let session_root = validated_cleanup_root(
            &workspace.worktree_root,
            &workspace.session_id,
            &workspace.cwd,
        )?;
        workspace.verify()?;

        let access_root = workspace.access_root(&session_root);
        if retained_plan.is_none() {
            workspace.start_phase(workspace.scan_budget);
            *retained_plan = Some(CleanupPlan::new(scan_cleanup_targets(
                workspace,
                &access_root,
            )?));
        }
        workspace.start_phase(workspace.removal_budget);
        let result = remove_cleanup_plan(
            workspace,
            &session_root,
            &access_root,
            retained_plan.as_mut().expect("cleanup plan initialized"),
            before_child_remove,
        );
        if result.is_ok() {
            // Explicit later invocations can observe newly rebuilt targets; the
            // deletion broker drops this workspace after successful completion.
            *retained_plan = None;
        }
        result
    })();
    workspace.end_pass();
    outcome
}

fn scan_cleanup_targets(
    workspace: &CleanupWorkspace,
    access_root: &Path,
) -> Result<Vec<CleanupTarget>> {
    let mut candidates = Vec::new();
    let mut pending = vec![PathBuf::new()];
    let mut visited = 0_usize;
    while let Some(directory) = pending.pop() {
        workspace.verify()?;
        workspace.check_budget()?;
        visited = visited.saturating_add(1);
        if visited > MAX_CLEANUP_DIRECTORIES {
            bail!("session worktree cleanup exceeded {MAX_CLEANUP_DIRECTORIES} directories");
        }
        let Some(handle) = open_cleanup_scan_directory(workspace, access_root, &directory)? else {
            continue;
        };
        let directory_path = access_root.join(&directory);
        let scan_root = directory_access_root(&handle, &directory_path);
        for entry in std::fs::read_dir(&scan_root)
            .with_context(|| format!("reading worktree directory {}", directory_path.display()))?
        {
            let entry = entry
                .with_context(|| format!("reading worktree entry below {}", directory.display()))?;
            let file_type = entry.file_type().with_context(|| {
                format!("reading worktree entry type {}", entry.path().display())
            })?;
            if !file_type.is_dir() || file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let relative_path = directory.join(&name);
            let path = access_root.join(&relative_path);
            if name == OsStr::new("target")
                && let Some(directory) =
                    open_cleanup_scan_directory(workspace, access_root, &relative_path)?
                && cargo_target_markers_match(&directory)?
            {
                if candidates.len() >= MAX_CLEANUP_TARGETS {
                    bail!(
                        "session cleanup exceeded {MAX_CLEANUP_TARGETS} observed Cargo targets; preserving artifacts"
                    );
                }
                candidates.push(CleanupTarget { path, directory });
                continue;
            }
            if matches!(name.to_str(), Some(".git" | "node_modules" | "vendor")) {
                continue;
            }
            pending.push(relative_path);
        }
    }

    Ok(candidates)
}

/// Linux must resolve every scan component from the retained Session root.
/// Unsupported kernels fail rather than falling back to pathname traversal.
fn open_cleanup_scan_directory(
    workspace: &CleanupWorkspace,
    access_root: &Path,
    relative: &Path,
) -> Result<Option<File>> {
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{Mode, OFlags, ResolveFlags, openat2};
        let _ = access_root;
        let relative = if relative.as_os_str().is_empty() {
            Path::new(".")
        } else {
            relative
        };
        match openat2(
            workspace.directory.as_ref(),
            relative,
            OFlags::RDONLY
                | OFlags::DIRECTORY
                | OFlags::NOFOLLOW
                | OFlags::NONBLOCK
                | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
        ) {
            Ok(directory) => Ok(Some(File::from(directory))),
            Err(
                rustix::io::Errno::LOOP
                | rustix::io::Errno::XDEV
                | rustix::io::Errno::NOENT
                | rustix::io::Errno::NOTDIR,
            ) => Ok(None),
            Err(error) => Err(error).context("opening bounded cleanup scan directory"),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = workspace;
        match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(access_root.join(relative))
        {
            Ok(directory) => Ok(Some(directory)),
            Err(error) => Err(error).context("opening cleanup scan directory"),
        }
    }
}

#[cfg(test)]
fn remove_cleanup_targets(
    workspace: &CleanupWorkspace,
    session_root: &Path,
    access_root: &Path,
    candidates: Vec<CleanupTarget>,
    before_child_remove: &impl Fn(&Path) -> Result<()>,
) -> Result<Vec<PathBuf>> {
    remove_cleanup_plan(
        workspace,
        session_root,
        access_root,
        &mut CleanupPlan::new(candidates),
        before_child_remove,
    )
}

fn remove_cleanup_plan(
    workspace: &CleanupWorkspace,
    session_root: &Path,
    access_root: &Path,
    plan: &mut CleanupPlan,
    before_child_remove: &impl Fn(&Path) -> Result<()>,
) -> Result<Vec<PathBuf>> {
    #[cfg(target_os = "linux")]
    let mut content_entries = 0;
    while let Some(target) = plan.targets.get(plan.completed.len()) {
        workspace.check_budget()?;
        target.verify(workspace)?;
        #[cfg(target_os = "linux")]
        let needs_markers = plan.finalization.is_none();
        #[cfg(not(target_os = "linux"))]
        let needs_markers = true;
        if needs_markers && !cargo_target_markers_match(&target.directory)? {
            return Err(CleanupTargetChanged.into());
        }
        let canonical_target = target
            .path
            .canonicalize()
            .with_context(|| format!("canonicalizing Cargo target {}", target.path.display()))?;
        if !canonical_target.starts_with(session_root)
            || canonical_target.file_name() != Some(OsStr::new("target"))
        {
            bail!(
                "refusing Cargo target outside session worktree: {}",
                canonical_target.display()
            );
        }
        #[cfg(target_os = "linux")]
        {
            if plan.finalization.is_none() {
                clear_cleanup_directory(
                    workspace,
                    target,
                    &target.directory,
                    Path::new(""),
                    0,
                    &mut content_entries,
                    before_child_remove,
                )?;
                plan.finalization = Some(CleanupFinalization::capture(target)?);
            }
            plan.finalization
                .as_mut()
                .expect("finalization captured")
                .finish(workspace, target, before_child_remove)?;
        }
        #[cfg(not(target_os = "linux"))]
        {
            let contents_root = directory_access_root(&target.directory, &target.path);
            for entry in std::fs::read_dir(&contents_root)? {
                let entry = entry?;
                target.verify(workspace)?;
                before_child_remove(&entry.path())?;
                if entry.file_type()?.is_dir() {
                    std::fs::remove_dir_all(entry.path())?;
                } else {
                    std::fs::remove_file(entry.path())?;
                }
            }
        }
        target.verify(workspace)?;
        // Retain the directory structure. A name unlink after identity checking
        // could delete an independently substituted empty directory. Contents
        // above remain attached to the original target on Linux.
        plan.completed
            .push(session_root.join(target.path.strip_prefix(access_root)?));
        #[cfg(target_os = "linux")]
        {
            plan.finalization = None;
        }
    }
    Ok(plan.completed.clone())
}

#[cfg(target_os = "linux")]
struct CleanupMarker {
    name: &'static str,
    directory_entry: File,
    removed: bool,
}

#[cfg(target_os = "linux")]
struct CleanupFinalization {
    markers: [CleanupMarker; 2],
}

#[cfg(target_os = "linux")]
impl CleanupFinalization {
    fn capture(target: &CleanupTarget) -> Result<Self> {
        use rustix::fs::OFlags;
        let capture = |name| -> Result<CleanupMarker> {
            let directory_entry = open_cleanup_content_entry(
                &target.directory,
                Path::new(name),
                OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            )?;
            if !directory_entry.metadata()?.is_file() {
                return Err(CleanupTargetChanged.into());
            }
            Ok(CleanupMarker {
                name,
                directory_entry,
                removed: false,
            })
        };
        let finalization = Self {
            markers: [capture(".rustc_info.json")?, capture("CACHEDIR.TAG")?],
        };
        finalization.verify_markers(target)?;
        Ok(finalization)
    }

    fn verify_markers(&self, target: &CleanupTarget) -> Result<()> {
        use rustix::fs::OFlags;
        let access = directory_access_root(&target.directory, &target.path);
        for marker in &self.markers {
            if marker.removed {
                match std::fs::symlink_metadata(access.join(marker.name)) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.into()),
                    Ok(_) => return Err(CleanupTargetChanged.into()),
                }
            }
            let current = open_cleanup_content_entry(
                &target.directory,
                Path::new(marker.name),
                OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            )?
            .metadata()?;
            let original = marker.directory_entry.metadata()?;
            if current.dev() != original.dev()
                || current.ino() != original.ino()
                || current.file_type() != original.file_type()
            {
                return Err(CleanupTargetChanged.into());
            }
            if marker.name == "CACHEDIR.TAG" {
                // Reopen the pinned regular object, never a substituted name.
                let file = File::open(directory_access_root(
                    &marker.directory_entry,
                    &access.join(marker.name),
                ))?;
                if !cargo_cache_tag_matches(file)? {
                    return Err(CleanupTargetChanged.into());
                }
            }
        }
        Ok(())
    }

    fn finish(
        &mut self,
        workspace: &CleanupWorkspace,
        target: &CleanupTarget,
        before_child_remove: &impl Fn(&Path) -> Result<()>,
    ) -> Result<()> {
        use rustix::fs::{AtFlags, unlinkat};
        let access = directory_access_root(&target.directory, &target.path);
        for index in 0..self.markers.len() {
            target.verify(workspace)?;
            self.verify_markers(target)?;
            if self.markers[index].removed {
                continue;
            }
            let name = self.markers[index].name;
            before_child_remove(&access.join(name))?;
            target.verify(workspace)?;
            self.verify_markers(target)?;
            // Record only a successful unlink, before any later fallible check.
            // The final comparison/name unlink remains non-atomic.
            unlinkat(&target.directory, name, AtFlags::empty())?;
            self.markers[index].removed = true;
            target.verify(workspace)?;
        }
        self.verify_markers(target)
    }
}

#[cfg(target_os = "linux")]
fn open_cleanup_content_directory(directory: &File, name: &Path) -> Result<File> {
    use rustix::fs::OFlags;
    open_cleanup_content_entry(
        directory,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
    )
}

#[cfg(target_os = "linux")]
fn open_cleanup_content_entry(
    directory: &File,
    name: &Path,
    flags: rustix::fs::OFlags,
) -> Result<File> {
    use rustix::fs::{Mode, ResolveFlags, openat2};
    match openat2(
        directory,
        name,
        flags,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    ) {
        Ok(handle) => Ok(File::from(handle)),
        Err(
            rustix::io::Errno::LOOP
            | rustix::io::Errno::XDEV
            | rustix::io::Errno::NOENT
            | rustix::io::Errno::NOTDIR,
        ) => Err(CleanupTargetChanged.into()),
        Err(error) => Err(error).context("opening bounded Cargo cleanup descendant"),
    }
}

#[cfg(target_os = "linux")]
fn verify_cleanup_content_directory(
    workspace: &CleanupWorkspace,
    target: &CleanupTarget,
    directory: &File,
    relative: &Path,
) -> Result<()> {
    target.verify(workspace)?;
    if !relative.as_os_str().is_empty() {
        let current = open_cleanup_content_directory(&target.directory, relative)?;
        let current = current.metadata()?;
        let original = directory.metadata()?;
        if current.dev() != original.dev() || current.ino() != original.ino() {
            return Err(CleanupTargetChanged.into());
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn clear_cleanup_directory(
    workspace: &CleanupWorkspace,
    target: &CleanupTarget,
    directory: &File,
    relative: &Path,
    depth: usize,
    entries: &mut usize,
    before_child_remove: &impl Fn(&Path) -> Result<()>,
) -> Result<()> {
    use rustix::fs::{AtFlags, OFlags, unlinkat};
    if depth > MAX_CLEANUP_CONTENT_DEPTH {
        bail!("Cargo cleanup exceeded {MAX_CLEANUP_CONTENT_DEPTH} descendant levels");
    }
    verify_cleanup_content_directory(workspace, target, directory, relative)?;
    let access = directory_access_root(directory, &target.path.join(relative));
    for entry in std::fs::read_dir(&access)? {
        let entry = entry?;
        *entries += 1;
        if *entries > MAX_CLEANUP_CONTENT_ENTRIES {
            bail!("Cargo cleanup exceeded {MAX_CLEANUP_CONTENT_ENTRIES} content entries");
        }
        workspace.check_budget()?;
        verify_cleanup_content_directory(workspace, target, directory, relative)?;
        let name = entry.file_name();
        if relative.as_os_str().is_empty()
            && matches!(name.to_str(), Some(".rustc_info.json" | "CACHEDIR.TAG"))
        {
            // The plan captures and finalizes these only after content success.
            continue;
        }
        let observed = std::fs::symlink_metadata(entry.path())?;
        if observed.is_dir() {
            let child = open_cleanup_content_directory(directory, Path::new(&name))?;
            let opened = child.metadata()?;
            if opened.dev() != observed.dev() || opened.ino() != observed.ino() {
                return Err(CleanupTargetChanged.into());
            }
            before_child_remove(&entry.path())?;
            clear_cleanup_directory(
                workspace,
                target,
                &child,
                &relative.join(name),
                depth + 1,
                entries,
                before_child_remove,
            )?;
        } else {
            // O_PATH pins the node without reading it, opening a device, waiting
            // for FIFO peers or following a final symbolic link.
            let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let original = open_cleanup_content_entry(directory, Path::new(&name), flags)?;
            let held = original.metadata()?;
            if held.dev() != observed.dev()
                || held.ino() != observed.ino()
                || held.file_type() != observed.file_type()
            {
                return Err(CleanupTargetChanged.into());
            }
            before_child_remove(&entry.path())?;
            verify_cleanup_content_directory(workspace, target, directory, relative)?;
            let current = open_cleanup_content_entry(directory, Path::new(&name), flags)?;
            let current = current.metadata()?;
            if current.dev() != held.dev()
                || current.ino() != held.ino()
                || current.file_type() != held.file_type()
            {
                return Err(CleanupTargetChanged.into());
            }
            // Only unlink this name in the retained parent. Never follow links
            // or use AT_REMOVEDIR. The last comparison and unlink are not atomic.
            unlinkat(directory, name, AtFlags::empty())?;
        }
        verify_cleanup_content_directory(workspace, target, directory, relative)?;
    }
    // No directory-name unlink: retain empty descendants as well as the target.
    Ok(())
}

#[cfg(test)]
fn observe_cargo_target_directory(path: &Path) -> Result<Option<File>> {
    let Ok(directory) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    else {
        return Ok(None);
    };
    if cargo_target_markers_match(&directory)? {
        Ok(Some(directory))
    } else {
        Ok(None)
    }
}

fn cargo_target_markers_match(directory: &File) -> Result<bool> {
    if open_regular_cargo_marker(directory, ".rustc_info.json").is_none() {
        return Ok(false);
    }
    let Some(file) = open_regular_cargo_marker(directory, "CACHEDIR.TAG") else {
        return Ok(false);
    };
    cargo_cache_tag_matches(file)
}

fn cargo_cache_tag_matches(file: File) -> Result<bool> {
    if file.metadata()?.len() > MAX_CARGO_CACHE_TAG_BYTES {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    if file
        .take(MAX_CARGO_CACHE_TAG_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_CARGO_CACHE_TAG_BYTES
    {
        return Ok(false);
    }
    let Ok(tag) = std::str::from_utf8(&bytes) else {
        return Ok(false);
    };
    Ok(tag.lines().any(|line| line == CARGO_CACHE_TAG_SIGNATURE))
}

fn open_regular_cargo_marker(directory: &File, name: &str) -> Option<File> {
    use rustix::fs::{Mode, OFlags, openat};
    let file = File::from(
        openat(
            directory,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()?,
    );
    file.metadata().ok()?.is_file().then_some(file)
}

fn validate_session_id(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        bail!("invalid session id {value:?}");
    }
    Ok(())
}

fn parse_remote_head(output: &str) -> Result<String> {
    output
        .lines()
        .find_map(|line| {
            let value = line.strip_prefix("ref: ")?;
            let (reference, target) = value.split_once('\t')?;
            (target == "HEAD" && reference.starts_with("refs/heads/")).then(|| reference.to_owned())
        })
        .context("origin did not advertise a default branch")
}

async fn git_ref_exists(repository: &Path, reference: &str) -> Result<bool> {
    let output = git_command(repository, ["show-ref", "--verify", "--quiet", reference]).await?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => bail!(
            "checking Git ref {reference:?} failed in {}: {}",
            repository.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}

async fn current_branch(repository: &Path) -> Result<Option<String>> {
    let output = git_command(repository, ["symbolic-ref", "--quiet", "--short", "HEAD"]).await?;
    match output.status.code() {
        Some(0) => Ok(Some(String::from_utf8(output.stdout)?.trim().to_owned())),
        Some(1) => Ok(None),
        _ => bail!(
            "checking current Git branch failed in {}: {}",
            repository.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}

async fn git_maybe<I, S>(repository: &Path, args: I) -> Result<Option<String>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = git_command(repository, args).await?;
    if output.status.success() {
        Ok(Some(String::from_utf8(output.stdout)?.trim().to_owned()))
    } else if String::from_utf8_lossy(&output.stderr).contains("not a git repository") {
        Ok(None)
    } else {
        bail!(
            "git repository probe failed in {}: {}",
            repository.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command as StdCommand;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "cowboy-session-workspace-{}-{}",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn moved_roots_keep_existing_sessions_under_the_previous_root() {
        let temp = TestDir::new();
        let primary = temp.0.join("scratch");
        let legacy = temp.0.join("worktrees");
        std::fs::create_dir_all(legacy.join("sess-old")).unwrap();
        std::fs::write(legacy.join("sess-file"), "").unwrap();
        let roots = WorktreeRoots::moved(primary.clone(), legacy.clone());

        assert_eq!(roots.for_session("sess-old"), legacy);
        assert_eq!(roots.for_session("sess-new"), primary);
        assert_eq!(roots.for_session("sess-file"), primary);
        assert_eq!(roots.for_session("../worktrees/sess-old"), primary);
        assert_eq!(
            roots.all().collect::<Vec<_>>(),
            [primary.as_path(), legacy.as_path()]
        );

        let unmoved = WorktreeRoots::moved(legacy.clone(), legacy.clone());
        assert_eq!(unmoved.all().collect::<Vec<_>>(), [legacy.as_path()]);
        assert_eq!(unmoved.for_session("sess-old"), legacy);
    }

    fn git(path: &Path, args: &[&str]) {
        let status = StdCommand::new("git")
            .arg("-C")
            .arg(path)
            .args(args)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "git {args:?} failed in {}",
            path.display()
        );
    }

    #[test]
    fn parses_symbolic_remote_head() {
        assert_eq!(
            parse_remote_head("ref: refs/heads/main\tHEAD\nabc\tHEAD\n").unwrap(),
            "refs/heads/main"
        );
        assert!(parse_remote_head("abc\tHEAD\n").is_err());
    }

    #[test]
    fn session_id_cannot_escape_machine_state() {
        assert!(validate_session_id("sess-123").is_ok());
        assert!(validate_session_id("../stable").is_err());
        assert!(validate_session_id("sess_123").is_err());
    }

    fn write_cargo_target(path: &Path) {
        std::fs::create_dir_all(path.join("debug/deps")).unwrap();
        std::fs::write(path.join(".rustc_info.json"), "{}\n").unwrap();
        std::fs::write(
            path.join("CACHEDIR.TAG"),
            format!("{CARGO_CACHE_TAG_SIGNATURE}\n# cargo cache\n"),
        )
        .unwrap();
        std::fs::write(path.join("debug/deps/libtest.rlib"), "generated\n").unwrap();
    }

    #[tokio::test]
    async fn cleanup_clears_only_marked_targets_inside_exact_session_worktree() {
        let temp = TestDir::new();
        let managed = temp.0.join("managed");
        let session = managed.join("sess-clean");
        let selected = session.join("project/subdir");
        std::fs::create_dir_all(&selected).unwrap();
        write_cargo_target(&session.join("target"));
        write_cargo_target(&session.join("native/replay/target"));
        std::fs::create_dir_all(session.join("examples/target")).unwrap();
        std::fs::write(session.join("examples/target/keep.txt"), "source\n").unwrap();

        let outside = temp.0.join("outside/target");
        write_cargo_target(&outside);
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.parent().unwrap(), session.join("linked-outside"))
            .unwrap();

        let observed = capture_cleanup_workspace(&managed, "sess-clean", &selected).unwrap();
        let removed = cleanup_build_artifacts(&observed).await.unwrap();

        assert_eq!(removed.len(), 2);
        for path in [session.join("target"), session.join("native/replay/target")] {
            assert!(path.is_dir());
            assert_only_directories(&path);
        }
        assert!(session.join("examples/target/keep.txt").is_file());
        assert!(outside.join("debug/deps/libtest.rlib").is_file());
    }

    #[tokio::test]
    async fn cleanup_retains_directory_identity_and_allows_later_cargo_rebuild() {
        let temp = TestDir::new();
        let managed = temp.0.join("managed");
        let session = managed.join("sess-retained-target");
        let target = session.join("target");
        write_cargo_target(&target);
        let original = File::open(&target).unwrap();
        let observation =
            capture_cleanup_workspace(&managed, "sess-retained-target", &session).unwrap();
        for _ in 0..2 {
            assert_eq!(
                cleanup_build_artifacts(&observation).await.unwrap(),
                vec![target.clone()]
            );
            let retained = std::fs::symlink_metadata(&target).unwrap();
            assert!(retained.is_dir());
            assert_eq!(retained.dev(), original.metadata().unwrap().dev());
            assert_eq!(retained.ino(), original.metadata().unwrap().ino());
            assert_only_directories(&target);
            assert!(
                cleanup_build_artifacts(&observation)
                    .await
                    .unwrap()
                    .is_empty()
            );
            write_cargo_target(&target);
        }
    }

    fn assert_only_directories(path: &Path) {
        for entry in std::fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            assert!(
                entry.file_type().unwrap().is_dir(),
                "{}",
                entry.path().display()
            );
            assert_only_directories(&entry.path());
        }
    }

    #[tokio::test]
    async fn cleanup_refuses_replaced_directory_and_preserves_both_objects() {
        let temp = TestDir::new();
        let managed = temp.0.join("managed");
        let session = managed.join("sess-replaced");
        let original = managed.join("retained-original");
        write_cargo_target(&session.join("target"));
        let observation = capture_cleanup_workspace(&managed, "sess-replaced", &session).unwrap();
        std::fs::rename(&session, &original).unwrap();
        write_cargo_target(&session.join("target"));
        std::fs::write(
            session.join("target/debug/deps/libtest.rlib"),
            "replacement",
        )
        .unwrap();
        #[cfg(target_os = "linux")]
        assert_eq!(
            std::fs::read_to_string(
                observation
                    .access_root(&session)
                    .join("target/debug/deps/libtest.rlib")
            )
            .unwrap(),
            "generated\n"
        );
        let error = cleanup_build_artifacts(&observation).await.unwrap_err();
        assert!(error.downcast_ref::<CleanupRootChanged>().is_some());
        assert!(session.join("target/debug/deps/libtest.rlib").is_file());
        assert!(original.join("target/debug/deps/libtest.rlib").is_file());

        std::fs::remove_dir_all(&session).unwrap();
        let error = cleanup_build_artifacts(&observation).await.unwrap_err();
        assert!(error.downcast_ref::<CleanupRootChanged>().is_some());
        std::fs::write(&session, "replacement file").unwrap();
        let error = cleanup_build_artifacts(&observation).await.unwrap_err();
        assert!(error.downcast_ref::<CleanupRootChanged>().is_some());
        std::fs::remove_file(&session).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&original, &session).unwrap();
            let error = cleanup_build_artifacts(&observation).await.unwrap_err();
            assert!(error.downcast_ref::<CleanupRootChanged>().is_some());
            assert!(original.join("target/debug/deps/libtest.rlib").is_file());
        }
    }

    #[tokio::test]
    async fn cleanup_target_budget_preserves_every_candidate_before_any_removal() {
        let temp = TestDir::new();
        let managed = temp.0.join("managed");
        let session = managed.join("sess-budget");
        for index in 0..=MAX_CLEANUP_TARGETS {
            write_cargo_target(&session.join(format!("project-{index}/target")));
        }
        let workspace = capture_cleanup_workspace(&managed, "sess-budget", &session).unwrap();
        let error = cleanup_build_artifacts(&workspace).await.unwrap_err();
        assert!(error.to_string().contains("observed Cargo targets"));
        for index in 0..=MAX_CLEANUP_TARGETS {
            assert!(
                session
                    .join(format!("project-{index}/target/debug/deps/libtest.rlib"))
                    .is_file()
            );
        }
        std::fs::remove_dir_all(session.join(format!("project-{MAX_CLEANUP_TARGETS}"))).unwrap();
        let removed = cleanup_build_artifacts(&workspace).await.unwrap();
        assert_eq!(removed.len(), MAX_CLEANUP_TARGETS);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn cleanup_scan_refuses_linked_ancestors_and_escaping_paths() {
        let temp = TestDir::new();
        let managed = temp.0.join("managed");
        let session = managed.join("sess-scan");
        write_cargo_target(&session.join("project/target"));
        let outside = temp.0.join("outside");
        write_cargo_target(&outside.join("target"));
        let workspace = capture_cleanup_workspace(&managed, "sess-scan", &session).unwrap();
        let access = workspace.access_root(&session);
        std::fs::rename(session.join("project"), session.join("original-project")).unwrap();
        std::os::unix::fs::symlink(&outside, session.join("project")).unwrap();
        for path in ["project", "project/target", "../outside", "/tmp"] {
            assert!(
                open_cleanup_scan_directory(&workspace, &access, Path::new(path))
                    .unwrap()
                    .is_none(),
                "{path}"
            );
        }
        let cleared = cleanup_build_artifacts_sync(&workspace).unwrap();
        assert_eq!(cleared, vec![session.join("original-project/target")]);
        assert!(outside.join("target/debug/deps/libtest.rlib").is_file());
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires explicitly isolated private mount namespace"]
    fn cleanup_scan_refuses_same_device_bind_mounts() {
        assert_eq!(
            std::env::var("COWBOY_TEST_CLEANUP_MOUNT_NAMESPACE").as_deref(),
            Ok("1")
        );
        let temp = TestDir::new();
        let managed = temp.0.join("managed");
        let session = managed.join("sess-mount-scan");
        write_cargo_target(&session.join("local/target"));
        let outside = temp.0.join("outside");
        write_cargo_target(&outside.join("target"));
        struct Mounts(Vec<PathBuf>);
        impl Drop for Mounts {
            fn drop(&mut self) {
                for path in self.0.iter().rev() {
                    assert!(
                        std::process::Command::new("umount")
                            .arg(path)
                            .status()
                            .unwrap()
                            .success()
                    );
                }
            }
        }
        let mut mounts = Mounts(Vec::new());
        for (source, destination) in [
            (outside.clone(), session.join("mounted-project")),
            (outside.join("target"), session.join("direct/target")),
        ] {
            std::fs::create_dir_all(&destination).unwrap();
            assert!(
                std::process::Command::new("mount")
                    .arg("--bind")
                    .arg(source)
                    .arg(&destination)
                    .status()
                    .unwrap()
                    .success()
            );
            mounts.0.push(destination);
        }
        let workspace = capture_cleanup_workspace(&managed, "sess-mount-scan", &session).unwrap();
        let access = workspace.access_root(&session);
        for relative in ["mounted-project", "mounted-project/target", "direct/target"] {
            assert_eq!(
                std::fs::metadata(session.join(relative)).unwrap().dev(),
                workspace.directory.metadata().unwrap().dev()
            );
            assert!(
                open_cleanup_scan_directory(&workspace, &access, Path::new(relative))
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(
            cleanup_build_artifacts_sync(&workspace).unwrap(),
            vec![session.join("local/target")]
        );
        assert!(outside.join("target/debug/deps/libtest.rlib").is_file());
        assert_only_directories(&session.join("local/target"));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn cleanup_descendant_rename_after_leaf_check_preserves_replacement_contents() {
        let temp = TestDir::new();
        let (workspace, session, access, target) = observed_cleanup_target(&temp);
        let debug = session.join("project/target/debug");
        let original = session.join("original-debug");
        let replaced = std::sync::atomic::AtomicBool::new(false);
        let error = remove_cleanup_targets(&workspace, &session, &access, vec![target], &|path| {
            if path.file_name() == Some(OsStr::new("libtest.rlib")) {
                assert!(!replaced.swap(true, Ordering::SeqCst));
                std::fs::rename(&debug, &original)?;
                std::fs::create_dir_all(debug.join("deps"))?;
                std::fs::write(debug.join("deps/libtest.rlib"), "replacement")?;
                std::fs::write(debug.join("source.txt"), "preserve")?;
            }
            Ok(())
        })
        .unwrap_err();
        assert!(replaced.load(Ordering::SeqCst));
        assert!(error.downcast_ref::<CleanupTargetChanged>().is_some());
        assert_eq!(
            std::fs::read_to_string(debug.join("deps/libtest.rlib")).unwrap(),
            "replacement"
        );
        assert_eq!(
            std::fs::read_to_string(debug.join("source.txt")).unwrap(),
            "preserve"
        );
        assert!(original.join("deps/libtest.rlib").is_file());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn cleanup_leaf_replacement_after_observation_preserves_both_nodes() {
        for original_link in [false, true] {
            for replacement in ["regular", "link", "directory", "missing"] {
                let temp = TestDir::new();
                let (workspace, session, access, target) = observed_cleanup_target(&temp);
                let leaf = session.join("project/target/debug/deps/libtest.rlib");
                let retained = session.join("original-leaf");
                let foreign = temp.0.join("foreign.txt");
                std::fs::write(&foreign, "foreign").unwrap();
                if original_link {
                    std::fs::remove_file(&leaf).unwrap();
                    std::os::unix::fs::symlink(&foreign, &leaf).unwrap();
                }
                let changed = std::sync::atomic::AtomicBool::new(false);
                let error =
                    remove_cleanup_targets(&workspace, &session, &access, vec![target], &|path| {
                        if path.file_name() == Some(OsStr::new("libtest.rlib")) {
                            assert!(!changed.swap(true, Ordering::SeqCst));
                            std::fs::rename(&leaf, &retained)?;
                            match replacement {
                                "regular" => std::fs::write(&leaf, "replacement")?,
                                "link" => std::os::unix::fs::symlink(&foreign, &leaf)?,
                                "directory" => {
                                    std::fs::create_dir(&leaf)?;
                                    std::fs::write(leaf.join("source.txt"), "preserve")?;
                                }
                                "missing" => {}
                                _ => unreachable!(),
                            }
                        }
                        Ok(())
                    })
                    .unwrap_err();
                assert!(changed.load(Ordering::SeqCst));
                assert!(
                    error.downcast_ref::<CleanupTargetChanged>().is_some(),
                    "{original_link}/{replacement}: {error}"
                );
                assert_eq!(
                    std::fs::read_to_string(&retained).unwrap(),
                    if original_link {
                        "foreign"
                    } else {
                        "generated\n"
                    }
                );
                assert_eq!(std::fs::read_to_string(&foreign).unwrap(), "foreign");
                match replacement {
                    "regular" => assert_eq!(std::fs::read_to_string(&leaf).unwrap(), "replacement"),
                    "link" => assert!(
                        std::fs::symlink_metadata(&leaf)
                            .unwrap()
                            .file_type()
                            .is_symlink()
                    ),
                    "directory" => assert_eq!(
                        std::fs::read_to_string(leaf.join("source.txt")).unwrap(),
                        "preserve"
                    ),
                    "missing" => assert!(!leaf.exists()),
                    _ => unreachable!(),
                }
            }
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn cleanup_fifo_contents_finish_without_a_writer() {
        let temp = TestDir::new();
        let (workspace, session, _, _) = observed_cleanup_target(&temp);
        let target = session.join("project/target");
        crate::test_fifo(target.join("debug/deps/pipe")).unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            sender
                .send(cleanup_build_artifacts_sync(&workspace))
                .unwrap()
        });
        receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("content identity pin must not wait for a FIFO writer")
            .unwrap();
        thread.join().unwrap();
        assert_only_directories(&target);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn cleanup_preserves_root_markers_across_content_and_finalization_errors() {
        for fail_at_marker in [false, true] {
            let temp = TestDir::new();
            let (workspace, session, access, observation) = observed_cleanup_target(&temp);
            let target = session.join("project/target");
            let payloads = [
                target.join("debug/deps/libtest.rlib"),
                target.join("cache-one"),
                target.join("cache-two"),
            ];
            for path in &payloads[1..] {
                std::fs::write(path, "generated").unwrap();
            }
            let seen = std::sync::atomic::AtomicUsize::new(0);
            let marker_seen = std::sync::atomic::AtomicBool::new(false);
            let error =
                remove_cleanup_targets(&workspace, &session, &access, vec![observation], &|path| {
                    let marker = matches!(
                        path.file_name().and_then(OsStr::to_str),
                        Some(".rustc_info.json" | "CACHEDIR.TAG")
                    );
                    if marker {
                        marker_seen.store(true, Ordering::SeqCst);
                        assert!(payloads.iter().all(|path| !path.exists()));
                        if fail_at_marker {
                            return Err(std::io::Error::other(
                                "injected marker finalization error",
                            )
                            .into());
                        }
                    } else if matches!(
                        path.file_name().and_then(OsStr::to_str),
                        Some("libtest.rlib" | "cache-one" | "cache-two")
                    ) && seen.fetch_add(1, Ordering::SeqCst) == 1
                        && !fail_at_marker
                    {
                        return Err(std::io::Error::other("injected content error").into());
                    }
                    Ok(())
                })
                .unwrap_err();
            assert!(error.downcast_ref::<std::io::Error>().is_some());
            assert_eq!(marker_seen.load(Ordering::SeqCst), fail_at_marker);
            assert_eq!(
                payloads.iter().filter(|path| path.exists()).count(),
                if fail_at_marker { 0 } else { 2 }
            );
            assert!(observe_cargo_target_directory(&target).unwrap().is_some());
            assert_eq!(
                cleanup_build_artifacts_sync(&workspace).unwrap(),
                vec![target.clone()]
            );
            assert_only_directories(&target);
            assert!(cleanup_build_artifacts_sync(&workspace).unwrap().is_empty());
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires explicitly isolated private mount namespace"]
    fn cleanup_descendant_mount_before_or_after_open_preserves_both_objects() {
        assert_eq!(
            std::env::var("COWBOY_TEST_CLEANUP_MOUNT_NAMESPACE").as_deref(),
            Ok("1")
        );
        for (leaf, after_open) in [(false, false), (false, true), (true, false), (true, true)] {
            let temp = TestDir::new();
            let (workspace, session, access, target) = observed_cleanup_target(&temp);
            let destination = session.join(if leaf {
                "project/target/debug/deps/libtest.rlib"
            } else {
                "project/target/debug/deps"
            });
            let original = File::open(&destination).unwrap();
            let outside = temp.0.join("foreign");
            write_cargo_target(&outside);
            std::fs::write(outside.join("foreign.txt"), "foreign").unwrap();
            let source = if leaf {
                outside.join("foreign.txt")
            } else {
                outside.clone()
            };
            let name = if leaf { "libtest.rlib" } else { "deps" };
            struct MountGuard {
                path: PathBuf,
                mounted: std::sync::atomic::AtomicBool,
            }
            impl MountGuard {
                fn mount(&self, source: &Path) {
                    assert!(
                        std::process::Command::new("mount")
                            .arg("--bind")
                            .arg(source)
                            .arg(&self.path)
                            .status()
                            .unwrap()
                            .success()
                    );
                    self.mounted.store(true, Ordering::SeqCst);
                }
            }
            impl Drop for MountGuard {
                fn drop(&mut self) {
                    if self.mounted.load(Ordering::SeqCst) {
                        assert!(
                            std::process::Command::new("umount")
                                .arg(&self.path)
                                .status()
                                .unwrap()
                                .success()
                        );
                    }
                }
            }
            let guard = MountGuard {
                path: destination,
                mounted: std::sync::atomic::AtomicBool::new(false),
            };
            if !after_open {
                guard.mount(&source);
            }
            let error =
                remove_cleanup_targets(&workspace, &session, &access, vec![target], &|path| {
                    if after_open && path.file_name() == Some(OsStr::new(name)) {
                        guard.mount(&source);
                    }
                    Ok(())
                })
                .unwrap_err();
            assert!(guard.mounted.load(Ordering::SeqCst));
            assert!(
                error.downcast_ref::<CleanupTargetChanged>().is_some(),
                "leaf={leaf}/after_open={after_open}: {error}"
            );
            assert!(outside.join("debug/deps/libtest.rlib").is_file());
            assert!(outside.join("CACHEDIR.TAG").is_file());
            assert_eq!(
                std::fs::read_to_string(outside.join("foreign.txt")).unwrap(),
                "foreign"
            );
            if leaf {
                let mut contents = String::new();
                (&original).read_to_string(&mut contents).unwrap();
                assert_eq!(contents, "generated\n");
            } else {
                assert!(
                    directory_access_root(&original, Path::new("unused"))
                        .join("libtest.rlib")
                        .is_file()
                );
            }
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn cleanup_retains_descendant_inodes_and_does_not_follow_file_links() {
        let temp = TestDir::new();
        let (workspace, session, _, _) = observed_cleanup_target(&temp);
        let target = session.join("project/target");
        let debug = File::open(target.join("debug")).unwrap();
        let deps = File::open(target.join("debug/deps")).unwrap();
        let outside = temp.0.join("foreign.txt");
        std::fs::write(&outside, "foreign").unwrap();
        std::os::unix::fs::symlink(&outside, target.join("debug/deps/link")).unwrap();
        cleanup_build_artifacts_sync(&workspace).unwrap();
        for (path, held) in [
            (target.join("debug"), debug),
            (target.join("debug/deps"), deps),
        ] {
            let retained = std::fs::metadata(path).unwrap();
            assert_eq!(retained.dev(), held.metadata().unwrap().dev());
            assert_eq!(retained.ino(), held.metadata().unwrap().ino());
        }
        assert_only_directories(&target);
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "foreign");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn cleanup_content_depth_is_bounded_and_preserves_deeper_artifacts() {
        let temp = TestDir::new();
        let (workspace, session, _, _) = observed_cleanup_target(&temp);
        let target = session.join("project/target");
        let mut deepest = target.clone();
        for _ in 0..MAX_CLEANUP_CONTENT_DEPTH {
            deepest.push("d");
        }
        std::fs::create_dir_all(&deepest).unwrap();
        std::fs::write(deepest.join("artifact"), "generated").unwrap();
        cleanup_build_artifacts_sync(&workspace).unwrap();
        assert_only_directories(&target);
        write_cargo_target(&target);
        deepest.push("extra");
        std::fs::create_dir(&deepest).unwrap();
        std::fs::write(deepest.join("artifact"), "preserve").unwrap();
        let error = cleanup_build_artifacts_sync(&workspace).unwrap_err();
        assert!(error.to_string().contains("descendant levels"));
        assert_eq!(
            std::fs::read_to_string(deepest.join("artifact")).unwrap(),
            "preserve"
        );
    }

    fn observed_cleanup_target(
        temp: &TestDir,
    ) -> (CleanupWorkspace, PathBuf, PathBuf, CleanupTarget) {
        let managed = temp.0.join("managed");
        let session = managed.join("sess-observed");
        let target = session.join("project/target");
        write_cargo_target(&target);
        let workspace = capture_cleanup_workspace(&managed, "sess-observed", &session).unwrap();
        let access_root = workspace.access_root(&session);
        let path = access_root.join("project/target");
        let directory = observe_cargo_target_directory(&path).unwrap().unwrap();
        (
            workspace,
            session,
            access_root,
            CleanupTarget { path, directory },
        )
    }

    #[cfg(target_os = "linux")]
    fn fail_after_first_cleanup_marker(workspace: &CleanupWorkspace) {
        let error = cleanup_build_artifacts_sync_with_hook(workspace, &|path| {
            if path.file_name() == Some(OsStr::new("CACHEDIR.TAG")) {
                return Err(std::io::Error::other("injected second-marker error").into());
            }
            Ok(())
        })
        .unwrap_err();
        assert!(error.to_string().contains("injected second-marker error"));
        let plan = workspace.cleanup_plan.lock();
        let markers = &plan
            .as_ref()
            .unwrap()
            .finalization
            .as_ref()
            .unwrap()
            .markers;
        assert!(markers[0].removed);
        assert!(!markers[1].removed);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn cleanup_resumes_own_partial_marker_finalization_without_rescanning_contents() {
        let temp = TestDir::new();
        let (workspace, session, _, _) = observed_cleanup_target(&temp);
        let target = session.join("project/target");
        fail_after_first_cleanup_marker(&workspace);
        assert!(!target.join(".rustc_info.json").exists());
        assert!(target.join("CACHEDIR.TAG").is_file());
        assert!(!target.join("debug/deps/libtest.rlib").exists());
        let late = target.join("late-source.txt");
        std::fs::write(&late, "preserve").unwrap();
        fail_after_first_cleanup_marker(&workspace.clone());
        assert_eq!(
            cleanup_build_artifacts_sync(&workspace.clone()).unwrap(),
            vec![target.clone()]
        );
        assert!(!target.join("CACHEDIR.TAG").exists());
        assert_eq!(std::fs::read_to_string(&late).unwrap(), "preserve");
        assert!(workspace.cleanup_plan.lock().is_none());
        assert!(cleanup_build_artifacts_sync(&workspace).unwrap().is_empty());
        write_cargo_target(&target);
        cleanup_build_artifacts_sync(&workspace).unwrap();
        assert_only_directories(&target);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn partial_marker_retry_refuses_external_marker_and_directory_changes() {
        for case in [
            "replacement",
            "missing",
            "link",
            "fifo",
            "invalid-tag",
            "recreated",
            "target",
            "parent",
            "root",
        ] {
            let temp = TestDir::new();
            let (workspace, session, _, _) = observed_cleanup_target(&temp);
            let target = session.join("project/target");
            fail_after_first_cleanup_marker(&workspace);
            let tag = target.join("CACHEDIR.TAG");
            let late = target.join("late-source.txt");
            std::fs::write(&late, "preserve").unwrap();
            match case {
                "replacement" | "missing" | "link" | "fifo" => {
                    std::fs::rename(&tag, target.join("original-tag")).unwrap();
                    match case {
                        "replacement" => {
                            std::fs::write(&tag, CARGO_CACHE_TAG_SIGNATURE).unwrap();
                        }
                        "missing" => {}
                        "link" => {
                            std::os::unix::fs::symlink(target.join("original-tag"), &tag).unwrap()
                        }
                        "fifo" => crate::test_fifo(&tag).unwrap(),
                        _ => unreachable!(),
                    }
                }
                "invalid-tag" => std::fs::write(&tag, "withdrawn").unwrap(),
                "recreated" => std::fs::write(target.join(".rustc_info.json"), "{}").unwrap(),
                "target" => {
                    std::fs::rename(&target, session.join("original-target")).unwrap();
                    write_cargo_target(&target);
                }
                "parent" => {
                    std::fs::rename(session.join("project"), session.join("original-project"))
                        .unwrap();
                    write_cargo_target(&target);
                }
                "root" => {
                    std::fs::rename(&session, session.with_file_name("original-session")).unwrap();
                    write_cargo_target(&target);
                }
                _ => unreachable!(),
            }
            let invoked = std::sync::atomic::AtomicBool::new(false);
            let error = cleanup_build_artifacts_sync_with_hook(&workspace.clone(), &|_| {
                invoked.store(true, Ordering::SeqCst);
                Ok(())
            })
            .unwrap_err();
            if case == "root" {
                assert!(
                    error.downcast_ref::<CleanupRootChanged>().is_some(),
                    "{case}: {error}"
                );
            } else {
                assert!(
                    error.downcast_ref::<CleanupTargetChanged>().is_some(),
                    "{case}: {error}"
                );
            }
            assert!(!invoked.load(Ordering::SeqCst), "{case}");
            let original = match case {
                "target" => session.join("original-target"),
                "parent" => session.join("original-project/target"),
                "root" => session
                    .with_file_name("original-session")
                    .join("project/target"),
                _ => target.clone(),
            };
            assert_eq!(
                std::fs::read_to_string(original.join("late-source.txt")).unwrap(),
                "preserve",
                "{case}"
            );
            if matches!(case, "target" | "parent" | "root") {
                assert!(target.join("debug/deps/libtest.rlib").is_file(), "{case}");
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn many_file_target(session: &Path, files: usize) -> PathBuf {
        let target = session.join("target");
        write_cargo_target(&target);
        for index in 0..files {
            std::fs::write(target.join(format!("debug/deps/f{index}")), "generated").unwrap();
        }
        target
    }

    #[cfg(target_os = "linux")]
    fn remaining_files(target: &Path) -> usize {
        std::fs::read_dir(target.join("debug/deps"))
            .unwrap()
            .count()
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn an_expired_removal_budget_stops_safely_keeps_progress_and_a_retry_finishes() {
        let temp = TestDir::new();
        let managed = temp.0.join("managed");
        let session = managed.join("sess-budget");
        let target = many_file_target(&session, 200);
        let total = remaining_files(&target);
        let mut workspace = capture_cleanup_workspace(&managed, "sess-budget", &session).unwrap();
        workspace.removal_budget = Duration::from_secs(600);

        // The budget runs out part-way through, deterministically: on the tenth
        // removal the pass's deadline becomes "now", with no dependence on load.
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let error = cleanup_build_artifacts_sync_with_hook(&workspace, &|_| {
            if calls.fetch_add(1, Ordering::SeqCst) + 1 == 10 {
                *workspace.pass_deadline.lock() = Some(std::time::Instant::now());
            }
            Ok(())
        })
        .unwrap_err();
        assert!(
            error.downcast_ref::<CleanupDeadlineExceeded>().is_some(),
            "{error:#}"
        );
        // It is an ordinary retryable failure, never a root or target change.
        assert!(error.downcast_ref::<CleanupRootChanged>().is_none());
        assert!(error.downcast_ref::<CleanupTargetChanged>().is_none());
        let remaining = remaining_files(&target);
        assert!(remaining > 0 && remaining < total, "remaining {remaining}");
        // Markers are only finalized after the content walk succeeds, so the
        // target is still eligible, and the retry plan and handles are retained.
        assert!(target.join(".rustc_info.json").is_file());
        assert!(target.join("CACHEDIR.TAG").is_file());
        assert!(workspace.cleanup_plan.lock().is_some());
        assert!(workspace.pass_deadline.lock().is_none());

        // A fresh budget continues from what is already gone and completes.
        workspace.removal_budget = Duration::from_secs(60);
        let removed = cleanup_build_artifacts_sync(&workspace).unwrap();
        assert_eq!(removed, vec![target.clone()]);
        assert!(target.is_dir());
        assert_only_directories(&target);
        assert!(!target.join(".rustc_info.json").exists());
        assert!(workspace.cleanup_plan.lock().is_none());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn an_expired_scan_budget_fails_before_any_effect_and_keeps_no_plan() {
        let temp = TestDir::new();
        let managed = temp.0.join("managed");
        let session = managed.join("sess-scan-budget");
        let target = many_file_target(&session, 20);
        let before = remaining_files(&target);
        let mut workspace =
            capture_cleanup_workspace(&managed, "sess-scan-budget", &session).unwrap();
        workspace.scan_budget = Duration::ZERO;
        let error = cleanup_build_artifacts_sync(&workspace).unwrap_err();
        assert!(error.downcast_ref::<CleanupDeadlineExceeded>().is_some());
        assert_eq!(remaining_files(&target), before);
        assert!(target.join("CACHEDIR.TAG").is_file());
        assert!(workspace.cleanup_plan.lock().is_none());
        assert!(workspace.pass_deadline.lock().is_none());
        // The scan keeps no progress, so the next pass starts over and succeeds.
        workspace.scan_budget = Duration::from_secs(60);
        assert_eq!(
            cleanup_build_artifacts_sync(&workspace).unwrap(),
            vec![target.clone()]
        );
        assert_only_directories(&target);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_spent_removal_budget_removes_nothing_and_the_plan_keeps_the_scan() {
        let temp = TestDir::new();
        let managed = temp.0.join("managed");
        let session = managed.join("sess-target-budget");
        let target = many_file_target(&session, 10);
        let total = remaining_files(&target);
        let mut workspace =
            capture_cleanup_workspace(&managed, "sess-target-budget", &session).unwrap();
        workspace.removal_budget = Duration::ZERO;
        let invoked = std::sync::atomic::AtomicBool::new(false);
        let error = cleanup_build_artifacts_sync_with_hook(&workspace, &|_| {
            invoked.store(true, Ordering::SeqCst);
            Ok(())
        })
        .unwrap_err();
        assert!(error.downcast_ref::<CleanupDeadlineExceeded>().is_some());
        // Nothing was touched, but the completed scan is kept for the retry. The
        // first content entry stops it; the check before each target is a
        // defensive duplicate, since every target has at least its two markers.
        assert!(!invoked.load(Ordering::SeqCst));
        assert_eq!(remaining_files(&target), total);
        assert!(workspace.cleanup_plan.lock().is_some());
        workspace.removal_budget = Duration::from_secs(60);
        assert_eq!(
            cleanup_build_artifacts_sync(&workspace).unwrap(),
            vec![target.clone()]
        );
        assert_only_directories(&target);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_default_budgets_leave_ordinary_cleanup_untouched() {
        let temp = TestDir::new();
        let managed = temp.0.join("managed");
        let session = managed.join("sess-default-budget");
        let target = many_file_target(&session, 50);
        let workspace =
            capture_cleanup_workspace(&managed, "sess-default-budget", &session).unwrap();
        assert_eq!(workspace.scan_budget, CLEANUP_SCAN_BUDGET);
        assert_eq!(workspace.removal_budget, CLEANUP_REMOVAL_BUDGET);
        assert_eq!(
            cleanup_build_artifacts_sync(&workspace).unwrap(),
            vec![target]
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires explicitly isolated private mount namespace"]
    fn partial_marker_retry_refuses_same_device_file_mount() {
        assert_eq!(
            std::env::var("COWBOY_TEST_CLEANUP_MOUNT_NAMESPACE").as_deref(),
            Ok("1")
        );
        let temp = TestDir::new();
        let (workspace, session, _, _) = observed_cleanup_target(&temp);
        let target = session.join("project/target");
        fail_after_first_cleanup_marker(&workspace);
        let marker = target.join("CACHEDIR.TAG");
        let foreign = temp.0.join("foreign-tag");
        std::fs::write(&foreign, CARGO_CACHE_TAG_SIGNATURE).unwrap();
        assert_eq!(
            std::fs::metadata(&foreign).unwrap().dev(),
            std::fs::metadata(&marker).unwrap().dev()
        );
        assert!(
            std::process::Command::new("mount")
                .arg("--bind")
                .arg(&foreign)
                .arg(&marker)
                .status()
                .unwrap()
                .success()
        );
        let result = cleanup_build_artifacts_sync(&workspace.clone());
        assert!(
            std::process::Command::new("umount")
                .arg(&marker)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            result
                .unwrap_err()
                .downcast_ref::<CleanupTargetChanged>()
                .is_some()
        );
        assert_eq!(
            std::fs::read_to_string(&foreign).unwrap(),
            CARGO_CACHE_TAG_SIGNATURE
        );
        assert!(marker.is_file());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn cleanup_retry_keeps_original_targets_across_workspace_clones() {
        for case in ["new-marked", "new-unmarked", "link", "missing", "parent"] {
            let temp = TestDir::new();
            let (workspace, session, _, _) = observed_cleanup_target(&temp);
            let target = session.join("project/target");
            let error = cleanup_build_artifacts_sync_with_hook(&workspace, &|_| {
                Err(std::io::Error::other("injected content error").into())
            })
            .unwrap_err();
            assert!(error.to_string().contains("injected content error"));
            let original = if case == "parent" {
                std::fs::rename(session.join("project"), session.join("original-project")).unwrap();
                write_cargo_target(&target);
                session.join("original-project/target")
            } else {
                let original = session.join("original-target");
                std::fs::rename(&target, &original).unwrap();
                match case {
                    "new-marked" => write_cargo_target(&target),
                    "new-unmarked" => {
                        std::fs::create_dir(&target).unwrap();
                        std::fs::write(target.join("source.txt"), "preserve").unwrap();
                    }
                    "link" => std::os::unix::fs::symlink(&original, &target).unwrap(),
                    "missing" => {}
                    _ => unreachable!(),
                }
                original
            };
            let retry = workspace.clone();
            let error = cleanup_build_artifacts_sync(&retry).unwrap_err();
            assert!(
                error.downcast_ref::<CleanupTargetChanged>().is_some(),
                "{case}: {error}"
            );
            assert!(original.join("debug/deps/libtest.rlib").is_file(), "{case}");
            if matches!(case, "new-marked" | "parent") {
                assert!(target.join("debug/deps/libtest.rlib").is_file(), "{case}");
            }
            if case == "new-unmarked" {
                assert!(target.join("source.txt").is_file());
            }
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn cleanup_retry_finishes_original_plan_without_rescanning_completed_targets() {
        let temp = TestDir::new();
        let (workspace, session, _, _) = observed_cleanup_target(&temp);
        write_cargo_target(&session.join("other/target"));
        let markers = std::sync::atomic::AtomicUsize::new(0);
        let error = cleanup_build_artifacts_sync_with_hook(&workspace, &|path| {
            if markers.load(Ordering::SeqCst) == 2 {
                return Err(std::io::Error::other("injected next-target error").into());
            }
            if matches!(
                path.file_name().and_then(OsStr::to_str),
                Some(".rustc_info.json" | "CACHEDIR.TAG")
            ) {
                markers.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        })
        .unwrap_err();
        assert!(error.to_string().contains("injected next-target error"));
        let completed = {
            let plan = workspace.cleanup_plan.lock();
            assert_eq!(plan.as_ref().unwrap().completed.len(), 1);
            plan.as_ref().unwrap().completed[0].clone()
        };
        std::fs::rename(&completed, session.join("completed-original")).unwrap();
        write_cargo_target(&completed);
        let late_target = session.join("late/target");
        write_cargo_target(&late_target);
        let cleared = cleanup_build_artifacts_sync(&workspace.clone()).unwrap();
        assert_eq!(cleared.len(), 2);
        assert!(cleared.contains(&completed));
        let pending = cleared.iter().find(|path| **path != completed).unwrap();
        assert_only_directories(pending);
        assert_only_directories(&session.join("completed-original"));
        assert!(completed.join("debug/deps/libtest.rlib").is_file());
        assert!(late_target.join("debug/deps/libtest.rlib").is_file());
        assert!(workspace.cleanup_plan.lock().is_none());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn cleanup_retry_clears_original_target_after_multiple_io_errors() {
        let temp = TestDir::new();
        let (workspace, session, _, _) = observed_cleanup_target(&temp);
        for _ in 0..2 {
            cleanup_build_artifacts_sync_with_hook(&workspace.clone(), &|_| {
                Err(std::io::Error::other("injected content error").into())
            })
            .unwrap_err();
            assert_eq!(
                workspace
                    .cleanup_plan
                    .lock()
                    .as_ref()
                    .unwrap()
                    .targets
                    .len(),
                1
            );
        }
        assert_eq!(
            cleanup_build_artifacts_sync(&workspace.clone()).unwrap(),
            vec![session.join("project/target")]
        );
        assert_only_directories(&session.join("project/target"));
        assert!(workspace.cleanup_plan.lock().is_none());
    }

    #[test]
    fn observed_target_refuses_replacements_and_marker_withdrawal() {
        for case in [
            "new-marked",
            "new-unmarked",
            "link",
            "missing",
            "parent",
            "marker",
        ] {
            let temp = TestDir::new();
            let (workspace, session, access_root, observation) = observed_cleanup_target(&temp);
            let target = session.join("project/target");
            let original = if case == "parent" {
                std::fs::rename(session.join("project"), session.join("original-project")).unwrap();
                write_cargo_target(&target);
                session.join("original-project/target")
            } else if case == "marker" {
                std::fs::remove_file(target.join("CACHEDIR.TAG")).unwrap();
                target.clone()
            } else {
                let original = session.join("original-target");
                std::fs::rename(&target, &original).unwrap();
                match case {
                    "new-marked" => write_cargo_target(&target),
                    "new-unmarked" => {
                        std::fs::create_dir(&target).unwrap();
                        std::fs::write(target.join("source.txt"), "preserve").unwrap();
                    }
                    "link" => std::os::unix::fs::symlink(&original, &target).unwrap(),
                    "missing" => {}
                    _ => unreachable!(),
                }
                original
            };
            let error = remove_cleanup_targets(
                &workspace,
                &session,
                &access_root,
                vec![observation],
                &|_| Ok(()),
            )
            .unwrap_err();
            assert!(
                error.downcast_ref::<CleanupTargetChanged>().is_some(),
                "{case}: {error}"
            );
            assert!(original.join("debug/deps/libtest.rlib").is_file(), "{case}");
            if matches!(case, "new-marked" | "parent") {
                assert!(target.join("debug/deps/libtest.rlib").is_file(), "{case}");
            }
            if case == "new-unmarked" {
                assert!(target.join("source.txt").is_file());
            }
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn target_rename_after_child_check_never_redirects_contents_into_replacement() {
        let temp = TestDir::new();
        let (workspace, session, access_root, observation) = observed_cleanup_target(&temp);
        let target = session.join("project/target");
        let original = session.join("original-target");
        let replaced = std::sync::atomic::AtomicBool::new(false);
        let error = remove_cleanup_targets(
            &workspace,
            &session,
            &access_root,
            vec![observation],
            &|_| {
                if !replaced.swap(true, Ordering::SeqCst) {
                    std::fs::rename(&target, &original)?;
                    write_cargo_target(&target);
                    std::fs::write(target.join("source.txt"), "replacement source")?;
                }
                Ok(())
            },
        )
        .unwrap_err();
        assert!(error.downcast_ref::<CleanupTargetChanged>().is_some());
        assert!(replaced.load(Ordering::SeqCst));
        assert!(target.join("debug/deps/libtest.rlib").is_file());
        assert_eq!(
            std::fs::read_to_string(target.join("source.txt")).unwrap(),
            "replacement source"
        );
    }

    #[tokio::test]
    async fn cleanup_preserves_targets_with_linked_or_oversized_markers() {
        for case in [
            "linked-info",
            "linked-tag",
            "oversized-tag",
            "invalid-tag",
            "tag-directory",
        ] {
            let temp = TestDir::new();
            let managed = temp.0.join("managed");
            let session = managed.join("sess-marker");
            let target = session.join("target");
            write_cargo_target(&target);
            match case {
                "linked-info" | "linked-tag" => {
                    let name = if case == "linked-info" {
                        ".rustc_info.json"
                    } else {
                        "CACHEDIR.TAG"
                    };
                    let external = temp.0.join("external-marker");
                    std::fs::rename(target.join(name), &external).unwrap();
                    std::os::unix::fs::symlink(&external, target.join(name)).unwrap();
                }
                "oversized-tag" => {
                    let mut content = format!("{CARGO_CACHE_TAG_SIGNATURE}\n").into_bytes();
                    content.resize(
                        usize::try_from(MAX_CARGO_CACHE_TAG_BYTES + 1).unwrap(),
                        b' ',
                    );
                    std::fs::write(target.join("CACHEDIR.TAG"), content).unwrap();
                }
                "invalid-tag" => std::fs::write(target.join("CACHEDIR.TAG"), [0xff]).unwrap(),
                "tag-directory" => {
                    std::fs::remove_file(target.join("CACHEDIR.TAG")).unwrap();
                    std::fs::create_dir(target.join("CACHEDIR.TAG")).unwrap();
                }
                _ => unreachable!(),
            }
            let observation = capture_cleanup_workspace(&managed, "sess-marker", &session).unwrap();
            assert!(
                cleanup_build_artifacts(&observation)
                    .await
                    .unwrap()
                    .is_empty(),
                "{case}"
            );
            assert!(target.join("debug/deps/libtest.rlib").is_file(), "{case}");
        }
    }

    #[test]
    fn cleanup_fifo_markers_finish_without_a_writer_and_preserve_artifacts() {
        for name in [".rustc_info.json", "CACHEDIR.TAG"] {
            let temp = TestDir::new();
            let managed = temp.0.join("managed");
            let session = managed.join("sess-fifo");
            let target = session.join("target");
            write_cargo_target(&target);
            std::fs::remove_file(target.join(name)).unwrap();
            crate::test_fifo(target.join(name)).unwrap();
            let observation = capture_cleanup_workspace(&managed, "sess-fifo", &session).unwrap();
            let (sender, receiver) = std::sync::mpsc::channel();
            let thread = std::thread::spawn(move || {
                sender
                    .send(cleanup_build_artifacts_sync(&observation))
                    .unwrap();
            });
            assert!(
                receiver
                    .recv_timeout(Duration::from_secs(2))
                    .expect("marker probing must not wait for a FIFO writer")
                    .unwrap()
                    .is_empty()
            );
            thread.join().unwrap();
            assert!(target.join("debug/deps/libtest.rlib").is_file());
        }
    }

    #[test]
    fn bounded_cache_tag_accepts_exact_size_limit() {
        let temp = TestDir::new();
        let target = temp.0.join("target");
        write_cargo_target(&target);
        let mut content = format!("{CARGO_CACHE_TAG_SIGNATURE}\n").into_bytes();
        content.resize(usize::try_from(MAX_CARGO_CACHE_TAG_BYTES).unwrap(), b' ');
        std::fs::write(target.join("CACHEDIR.TAG"), content).unwrap();
        assert!(observe_cargo_target_directory(&target).unwrap().is_some());
    }

    #[tokio::test]
    async fn cleanup_rejects_shared_or_mismatched_workspaces() {
        let temp = TestDir::new();
        let managed = temp.0.join("managed");
        let session = managed.join("sess-clean");
        let outside = temp.0.join("outside");
        std::fs::create_dir_all(&session).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        write_cargo_target(&session.join("target"));

        assert!(capture_cleanup_workspace(&managed, "sess-clean", &outside).is_err());
        assert!(session.join("target").is_dir());
        assert!(capture_cleanup_workspace(&managed, "../escape", &session).is_err());
    }

    #[tokio::test]
    async fn fetches_the_session_base_while_the_remote_tracking_ref_is_locked() {
        let temp = TestDir::new();
        let remote = temp.0.join("remote.git");
        let source = temp.0.join("source");
        let managed = temp.0.join("managed");
        git(&temp.0, &["init", "--bare", remote.to_str().unwrap()]);
        git(
            &temp.0,
            &["clone", remote.to_str().unwrap(), source.to_str().unwrap()],
        );
        git(&source, &["config", "user.name", "Cowboy Test"]);
        git(&source, &["config", "user.email", "test@example.invalid"]);
        std::fs::write(source.join("value.txt"), "first\n").unwrap();
        git(&source, &["add", "value.txt"]);
        git(&source, &["commit", "-m", "first"]);
        git(&source, &["push", "-u", "origin", "HEAD:main"]);
        git(&remote, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        std::fs::write(source.join("value.txt"), "second\n").unwrap();
        git(&source, &["commit", "-am", "second"]);
        git(&source, &["push", "origin", "HEAD:main"]);
        let published = git_output(&source, ["rev-parse", "HEAD"]).await.unwrap();
        git(
            &source,
            &["update-ref", "refs/remotes/origin/main", "HEAD~1"],
        );
        // Another fetch in this checkout holds the tracking ref, as when two
        // sessions are prepared at once (Falcon, 2026-11-01).
        let lock = source.join(".git/refs/remotes/origin/main.lock");
        std::fs::write(&lock, "").unwrap();

        let prepared = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: "sess-1".to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await
        .unwrap();
        assert_eq!(prepared.revision.as_deref(), Some(published.as_str()));
        std::fs::remove_file(&lock).unwrap();

        // Without contention the ordinary fetch still refreshes the tracking
        // ref that Review compares against.
        git(
            &source,
            &["update-ref", "refs/remotes/origin/main", "HEAD~1"],
        );
        prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: "sess-2".to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await
        .unwrap();
        assert_eq!(
            git_output(&source, ["rev-parse", "refs/remotes/origin/main"])
                .await
                .unwrap(),
            published
        );
    }

    #[tokio::test]
    async fn prepares_fresh_remote_worktree_without_touching_dirty_source() {
        let temp = TestDir::new();
        let remote = temp.0.join("remote.git");
        let source = temp.0.join("source");
        let managed = temp.0.join("managed");
        git(&temp.0, &["init", "--bare", remote.to_str().unwrap()]);
        git(
            &temp.0,
            &["clone", remote.to_str().unwrap(), source.to_str().unwrap()],
        );
        git(&source, &["config", "user.name", "Cowboy Test"]);
        git(&source, &["config", "user.email", "test@example.invalid"]);
        std::fs::write(source.join("value.txt"), "remote\n").unwrap();
        git(&source, &["add", "value.txt"]);
        git(&source, &["commit", "-m", "initial"]);
        git(&source, &["push", "-u", "origin", "HEAD:main"]);
        git(&remote, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        std::fs::write(source.join("value.txt"), "unfinished\n").unwrap();

        let prepared = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: "sess-1".to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await
        .unwrap();
        assert!(prepared.isolated);
        assert!(prepared.created);
        assert_ne!(prepared.path, source.display().to_string());
        assert_eq!(
            git_output(
                Path::new(&prepared.path),
                ["symbolic-ref", "--short", "HEAD"]
            )
            .await
            .unwrap(),
            "matrix/sess-1"
        );
        assert_eq!(
            git_output(
                &source,
                ["rev-parse", "refs/matrix/session-bases/sess-1^{commit}"],
            )
            .await
            .unwrap(),
            prepared.revision.clone().unwrap()
        );
        assert_eq!(
            std::fs::read_to_string(Path::new(&prepared.path).join("value.txt")).unwrap(),
            "remote\n"
        );
        assert_eq!(
            std::fs::read_to_string(source.join("value.txt")).unwrap(),
            "unfinished\n"
        );

        let unpublished = source.join("unpublished-subdir");
        std::fs::create_dir_all(&unpublished).unwrap();
        std::fs::write(unpublished.join("value.txt"), "not remote\n").unwrap();
        let failed = prepare(
            PrepareWorkspaceRequest {
                root: unpublished.display().to_string(),
                session_id: "sess-missing-subdir".to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await;
        assert!(failed.is_err());
        assert!(!managed.join("sess-missing-subdir").exists());
        assert!(
            !git_command(
                &source,
                [
                    "show-ref",
                    "--verify",
                    "refs/matrix/session-bases/sess-missing-subdir"
                ],
            )
            .await
            .unwrap()
            .status
            .success()
        );
        assert!(
            !git_command(
                &source,
                [
                    "show-ref",
                    "--verify",
                    "refs/heads/matrix/sess-missing-subdir"
                ],
            )
            .await
            .unwrap()
            .status
            .success()
        );
        assert!(
            !git_output(&source, ["worktree", "list", "--porcelain"])
                .await
                .unwrap()
                .contains("sess-missing-subdir")
        );

        let selected = source.join("nested");
        std::fs::create_dir_all(&selected).unwrap();
        std::fs::write(selected.join("value.txt"), "nested\n").unwrap();
        git(&source, &["add", "nested/value.txt"]);
        git(&source, &["commit", "-m", "nested"]);
        git(&source, &["push", "origin", "HEAD:main"]);
        let nested = prepare(
            PrepareWorkspaceRequest {
                root: selected.display().to_string(),
                session_id: "sess-nested".to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await
        .unwrap();
        assert!(nested.isolated);
        assert_eq!(
            std::fs::read_to_string(Path::new(&nested.path).join("value.txt")).unwrap(),
            "nested\n"
        );
        assert_eq!(Path::new(&nested.path).file_name(), selected.file_name());

        std::fs::write(Path::new(&prepared.path).join("local.txt"), "keep\n").unwrap();
        let reused = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: "sess-1".to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await
        .unwrap();
        assert!(!reused.created);
        assert_eq!(reused.path, prepared.path);
        assert!(Path::new(&reused.path).join("local.txt").is_file());

        let recoverable = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: "sess-recoverable".to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await
        .unwrap();
        std::fs::write(
            Path::new(&recoverable.path).join("unpublished.txt"),
            "keep this commit\n",
        )
        .unwrap();
        git(Path::new(&recoverable.path), &["add", "unpublished.txt"]);
        git(
            Path::new(&recoverable.path),
            &["commit", "-m", "unpublished session work"],
        );
        let unpublished_revision = git_output(Path::new(&recoverable.path), ["rev-parse", "HEAD"])
            .await
            .unwrap();
        std::fs::remove_dir_all(managed.join("sess-recoverable")).unwrap();
        let restore_request = || PrepareWorkspaceRequest {
            root: source.display().to_string(),
            session_id: "sess-recoverable".to_owned(),
            ..Default::default()
        };
        let (restored, concurrent) = tokio::join!(
            prepare(restore_request(), &managed),
            prepare(restore_request(), &managed)
        );
        let restored = restored.unwrap();
        let concurrent = concurrent.unwrap();
        assert_eq!(restored.path, concurrent.path);
        assert_ne!(restored.created, concurrent.created);
        assert_eq!(
            restored.revision.as_deref(),
            Some(unpublished_revision.as_str())
        );
        assert_eq!(
            std::fs::read_to_string(Path::new(&restored.path).join("unpublished.txt")).unwrap(),
            "keep this commit\n"
        );

        let legacy = managed.join("sess-legacy");
        git(
            &source,
            &[
                "worktree",
                "add",
                "--detach",
                legacy.to_str().unwrap(),
                "HEAD",
            ],
        );
        std::fs::write(legacy.join("legacy-dirty.txt"), "preserve me\n").unwrap();
        let migrated = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: "sess-legacy".to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await
        .unwrap();
        assert!(!migrated.created);
        assert_eq!(
            git_output(
                Path::new(&migrated.path),
                ["symbolic-ref", "--short", "HEAD"]
            )
            .await
            .unwrap(),
            "matrix/sess-legacy"
        );
        assert_eq!(
            std::fs::read_to_string(Path::new(&migrated.path).join("legacy-dirty.txt")).unwrap(),
            "preserve me\n"
        );

        let divergent = managed.join("sess-divergent");
        git(
            &source,
            &[
                "worktree",
                "add",
                "--detach",
                divergent.to_str().unwrap(),
                "HEAD",
            ],
        );
        let detached_revision = git_output(&divergent, ["rev-parse", "HEAD"]).await.unwrap();
        git(
            &source,
            &["update-ref", "refs/heads/cowboy/sess-divergent", "HEAD~1"],
        );
        let divergent_result = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: "sess-divergent".to_owned(),
                ..Default::default()
            },
            &managed,
        )
        .await;
        assert!(divergent_result.is_err());
        assert!(current_branch(&divergent).await.unwrap().is_none());
        assert_eq!(
            git_output(&divergent, ["rev-parse", "HEAD"]).await.unwrap(),
            detached_revision
        );
    }

    #[tokio::test]
    async fn isolates_local_commits_and_preserves_dirty_source_and_session_edits() {
        let temp = TestDir::new();
        let source = temp.0.join("source");
        let managed = temp.0.join("managed");
        git(&temp.0, &["init", source.to_str().unwrap()]);
        git(&source, &["config", "user.name", "Cowboy Test"]);
        git(&source, &["config", "user.email", "test@example.invalid"]);
        let request = || PrepareWorkspaceRequest {
            root: source.display().to_string(),
            session_id: "sess-local".to_owned(),
            ..Default::default()
        };
        assert!(
            prepare(request(), &managed)
                .await
                .unwrap_err()
                .to_string()
                .contains("initial commit")
        );
        std::fs::write(source.join("value.txt"), "committed").unwrap();
        git(&source, &["add", "value.txt"]);
        git(&source, &["commit", "-m", "initial"]);
        std::fs::write(source.join("value.txt"), "unfinished").unwrap();
        let prepared = prepare(request(), &managed).await.unwrap();
        assert!(prepared.isolated && prepared.created);
        assert_eq!(prepared.upstream_ref, None);
        assert_eq!(
            prepared.revision,
            Some(git_output(&source, ["rev-parse", "HEAD"]).await.unwrap())
        );
        let value = Path::new(&prepared.path).join("value.txt");
        assert_eq!(std::fs::read_to_string(&value).unwrap(), "committed");
        assert_eq!(
            std::fs::read_to_string(source.join("value.txt")).unwrap(),
            "unfinished"
        );
        std::fs::write(&value, "session edit").unwrap();
        assert!(!prepare(request(), &managed).await.unwrap().created);
        assert_eq!(std::fs::read_to_string(&value).unwrap(), "session edit");

        // A configured but unavailable remote must never fall back to local HEAD.
        git(
            &source,
            &["remote", "add", "origin", "/nonexistent-cowboy-test-remote"],
        );
        let remote_request = || PrepareWorkspaceRequest {
            root: source.display().to_string(),
            session_id: "sess-remote".to_owned(),
            ..Default::default()
        };
        assert!(prepare(remote_request(), &managed).await.is_err());
        git(&source, &["remote", "rename", "origin", "upstream"]);
        assert!(prepare(remote_request(), &managed).await.is_err());
        assert!(!managed.join("sess-remote").exists());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn a_fork_worktree_starts_from_its_source_state_without_writing_it() {
        let temp = TestDir::new();
        let source = temp.0.join("source");
        let managed = temp.0.join("managed");
        git(&temp.0, &["init", source.to_str().unwrap()]);
        git(&source, &["config", "user.name", "Cowboy Test"]);
        git(&source, &["config", "user.email", "test@example.invalid"]);
        std::fs::write(source.join(".gitignore"), "build/\n").unwrap();
        std::fs::write(source.join("tracked.txt"), "base").unwrap();
        std::fs::write(source.join("staged.txt"), "base").unwrap();
        git(&source, &["add", "."]);
        git(&source, &["commit", "-m", "initial"]);
        let request = |id: &str, base: Option<&str>| PrepareWorkspaceRequest {
            root: source.display().to_string(),
            session_id: id.to_owned(),
            base_session_id: base.map(str::to_owned),
            include_uncommitted: None,
            base_worktree: base.map(|base| managed.join(base)),
        };

        let parent = prepare(request("sess-parent", None), &managed)
            .await
            .unwrap();
        let parent_path = PathBuf::from(&parent.path);
        std::fs::write(parent_path.join("committed.txt"), "on branch").unwrap();
        git(&parent_path, &["add", "committed.txt"]);
        git(&parent_path, &["commit", "-m", "session work"]);
        std::fs::write(parent_path.join("tracked.txt"), "unstaged edit").unwrap();
        std::fs::write(parent_path.join("staged.txt"), "staged edit").unwrap();
        git(&parent_path, &["add", "staged.txt"]);
        std::fs::create_dir_all(parent_path.join("notes")).unwrap();
        std::fs::write(parent_path.join("notes/new.txt"), "untracked").unwrap();
        std::fs::create_dir_all(parent_path.join("build")).unwrap();
        std::fs::write(parent_path.join("build/out.bin"), "ignored").unwrap();
        // `git stash create` refuses intent-to-add entries; one whose file was
        // deleted is harmless and stays behind.
        std::fs::create_dir_all(parent_path.join("docs")).unwrap();
        std::fs::write(parent_path.join("docs/planned.md"), "intent").unwrap();
        std::fs::write(parent_path.join("dropped.md"), "gone").unwrap();
        git(
            &parent_path,
            &["add", "-N", "docs/planned.md", "dropped.md"],
        );
        std::fs::remove_file(parent_path.join("dropped.md")).unwrap();
        let status = || {
            std::process::Command::new("git")
                .args(["status", "--porcelain=v1", "--untracked-files=all"])
                .current_dir(&parent_path)
                .output()
                .unwrap()
                .stdout
        };
        let parent_status = status();

        let fork = prepare(request("sess-fork", Some("sess-parent")), &managed)
            .await
            .unwrap();
        let fork_path = PathBuf::from(&fork.path);
        assert!(fork.isolated && fork.created);
        assert_eq!(
            fork.revision,
            Some(
                git_output(&parent_path, ["rev-parse", "HEAD"])
                    .await
                    .unwrap()
            )
        );
        let read = |name: &str| std::fs::read_to_string(fork_path.join(name)).unwrap();
        assert_eq!(read("committed.txt"), "on branch");
        assert_eq!(read("tracked.txt"), "unstaged edit");
        assert_eq!(read("staged.txt"), "staged edit");
        assert_eq!(read("notes/new.txt"), "untracked");
        assert_eq!(read("docs/planned.md"), "intent");
        assert!(!fork_path.join("build").exists());
        assert_eq!(
            git_output(&fork_path, ["diff", "--name-only", "--diff-filter=A"])
                .await
                .unwrap(),
            "docs/planned.md"
        );
        assert_eq!(
            git_output(&fork_path, ["diff", "--cached", "--name-only"])
                .await
                .unwrap(),
            "staged.txt"
        );
        assert_eq!(
            git_output(&fork_path, ["branch", "--show-current"])
                .await
                .unwrap(),
            "matrix/sess-fork"
        );
        // The source worktree, its index and its stash list are untouched.
        assert_eq!(status(), parent_status);
        assert_eq!(
            git_output(&parent_path, ["stash", "list"]).await.unwrap(),
            ""
        );

        // An interrupted copy is never mistaken for a complete fork.
        std::fs::create_dir_all(managed.join(".forks")).unwrap();
        std::fs::write(managed.join(".forks").join("sess-fork"), b"").unwrap();
        assert!(
            prepare(request("sess-fork", Some("sess-parent")), &managed)
                .await
                .unwrap_err()
                .to_string()
                .contains("interrupted")
        );

        // Neither tree may route an untracked copy through a symlinked directory.
        let outside = temp.0.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, fork_path.join("linked")).unwrap();
        assert!(fork::real_ancestors(&fork_path, Path::new("linked/file.txt"), true).is_err());
        assert!(fork::real_ancestors(&fork_path, Path::new("fresh/dir/file.txt"), true).is_ok());
        assert!(fork_path.join("fresh/dir").is_dir());

        // A missing source worktree refuses rather than starting elsewhere.
        assert!(
            prepare(request("sess-orphan", Some("sess-gone")), &managed)
                .await
                .is_err()
        );
        assert!(!managed.join("sess-orphan").exists());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn refuses_linked_checkout_and_escaping_selection_without_mutating_existing_work() {
        let temp = TestDir::new();
        let source = temp.0.join("source");
        let managed = temp.0.join("managed");
        let outside = temp.0.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "outside").unwrap();
        git(&temp.0, &["init", source.to_str().unwrap()]);
        git(&source, &["config", "user.name", "Cowboy Test"]);
        git(&source, &["config", "user.email", "test@example.invalid"]);
        std::os::unix::fs::symlink(&outside, source.join("nested")).unwrap();
        git(&source, &["add", "nested"]);
        git(&source, &["commit", "-m", "linked subdirectory"]);
        // The selected source subdirectory is a dirty real directory, while
        // the committed version to be isolated links outside the checkout.
        std::fs::remove_file(source.join("nested")).unwrap();
        std::fs::create_dir(source.join("nested")).unwrap();
        let request = |root: &Path, id: &str| PrepareWorkspaceRequest {
            root: root.display().to_string(),
            session_id: id.to_owned(),
            ..Default::default()
        };
        let error = prepare(request(&source.join("nested"), "sess-new"), &managed)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("escapes new session worktree"));
        assert!(!managed.join("sess-new").exists());
        assert_eq!(
            std::fs::read_to_string(outside.join("keep.txt")).unwrap(),
            "outside"
        );

        std::os::unix::fs::symlink(&source, managed.join("sess-link")).unwrap();
        let error = prepare(request(&source, "sess-link"), &managed)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("not a real directory"));
        assert!(
            std::fs::symlink_metadata(managed.join("sess-link"))
                .unwrap()
                .file_type()
                .is_symlink()
        );

        let existing = managed.join("sess-existing");
        git(
            &source,
            &[
                "worktree",
                "add",
                "--detach",
                existing.to_str().unwrap(),
                "HEAD",
            ],
        );
        std::fs::write(existing.join("dirty.txt"), "preserve").unwrap();
        let error = prepare(request(&source.join("nested"), "sess-existing"), &managed)
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("escapes existing session worktree")
        );
        assert!(current_branch(&existing).await.unwrap().is_none());
        assert!(
            !git_ref_exists(&source, "refs/heads/matrix/sess-existing")
                .await
                .unwrap()
        );
        assert!(
            !git_ref_exists(&source, &legacy_session_branch_ref("sess-existing"))
                .await
                .unwrap()
        );
        assert_eq!(
            std::fs::read_to_string(existing.join("dirty.txt")).unwrap(),
            "preserve"
        );
        assert_eq!(
            std::fs::read_to_string(outside.join("keep.txt")).unwrap(),
            "outside"
        );
        // Internal links remain compatible; only an escape is refused.
        std::fs::remove_file(existing.join("nested")).unwrap();
        std::fs::create_dir(existing.join("internal")).unwrap();
        std::os::unix::fs::symlink("internal", existing.join("nested")).unwrap();
        let reused = prepare(request(&source.join("nested"), "sess-existing"), &managed)
            .await
            .unwrap();
        assert_eq!(Path::new(&reused.path), existing.join("internal"));
        assert!(!reused.created);
    }

    #[tokio::test]
    async fn leaves_non_git_workspace_shared() {
        let temp = TestDir::new();
        let prepared = prepare(
            PrepareWorkspaceRequest {
                root: temp.0.display().to_string(),
                session_id: "sess-2".to_owned(),
                ..Default::default()
            },
            &temp.0.join("managed"),
        )
        .await
        .unwrap();
        assert!(!prepared.isolated);
        assert_eq!(prepared.path, temp.0.display().to_string());
    }

    #[tokio::test]
    async fn corrupted_git_workspace_fails_closed() {
        let temp = TestDir::new();
        std::fs::write(temp.0.join(".git"), "not a gitdir\n").unwrap();
        let result = prepare(
            PrepareWorkspaceRequest {
                root: temp.0.display().to_string(),
                session_id: "sess-3".to_owned(),
                ..Default::default()
            },
            &temp.0.join("managed"),
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn fork_worktree_with_include_uncommitted_false_branches_from_committed_head_only() {
        let temp = TestDir::new();
        let source = temp.0.join("source");
        let managed = temp.0.join("managed");
        git(&temp.0, &["init", source.to_str().unwrap()]);
        git(&source, &["config", "user.name", "Cowboy Test"]);
        git(&source, &["config", "user.email", "test@example.com"]);
        std::fs::write(
            source.join("tracked.txt"),
            "base
",
        )
        .unwrap();
        git(&source, &["add", "tracked.txt"]);
        git(&source, &["commit", "-m", "initial"]);

        let parent = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: "sess-parent".to_owned(),
                base_session_id: None,
                include_uncommitted: None,
                base_worktree: None,
            },
            &managed,
        )
        .await
        .unwrap();
        let parent_dir = PathBuf::from(&parent.path);
        // Commit a new change on parent, plus leave dirty tracked + untracked files.
        std::fs::write(
            parent_dir.join("tracked.txt"),
            "committed-on-parent
",
        )
        .unwrap();
        git(&parent_dir, &["add", "tracked.txt"]);
        git(&parent_dir, &["commit", "-m", "parent commit"]);
        std::fs::write(
            parent_dir.join("tracked.txt"),
            "dirty-uncommitted
",
        )
        .unwrap();
        std::fs::write(
            parent_dir.join("scratch.tmp"),
            "untracked
",
        )
        .unwrap();

        let child = prepare(
            PrepareWorkspaceRequest {
                root: source.display().to_string(),
                session_id: "sess-child-head-only".to_owned(),
                base_session_id: Some("sess-parent".to_owned()),
                include_uncommitted: Some(false),
                base_worktree: Some(managed.join("sess-parent")),
            },
            &managed,
        )
        .await
        .unwrap();
        let child_dir = PathBuf::from(&child.path);
        assert_eq!(
            std::fs::read_to_string(child_dir.join("tracked.txt")).unwrap(),
            "committed-on-parent
",
            "child inherits parent committed HEAD without dirty tracked edits"
        );
        assert!(
            !child_dir.join("scratch.tmp").exists(),
            "child omits parent untracked files when include_uncommitted=false"
        );
    }
}
