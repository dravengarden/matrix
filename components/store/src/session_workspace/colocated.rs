use super::*;

mod advance;
mod base;
pub use advance::attest_existing_colocated;
pub use base::prepare_from_base;

#[allow(clippy::too_many_arguments)]
pub(super) async fn create_worktree(
    request: PrepareWorkspaceRequest,
    worktree_root: &Path,
    fork_marker: PathBuf,
    source: PathBuf,
    repository: PathBuf,
    relative_path: PathBuf,
    destination: PathBuf,
) -> Result<PreparedWorkspace> {
    let resolved = refs::resolve_session_branch(&repository, &request.session_id).await?;
    create_worktree_from_branch(
        request,
        worktree_root,
        fork_marker,
        source,
        repository,
        relative_path,
        destination,
        resolved.branch,
        resolved.branch_ref,
        resolved.existed,
        None,
    )
    .await
}

/// The caller has selected whether to create a new branch or reuse an
/// existing one. In particular, a colocated fork must never switch from
/// creating the requested snapshot to reusing a branch that appears later.
#[allow(clippy::too_many_arguments)]
async fn create_worktree_from_branch(
    request: PrepareWorkspaceRequest,
    worktree_root: &Path,
    fork_marker: PathBuf,
    source: PathBuf,
    repository: PathBuf,
    relative_path: PathBuf,
    destination: PathBuf,
    session_branch: String,
    session_branch_ref: String,
    branch_existed: bool,
    explicit_revision: Option<String>,
) -> Result<PreparedWorkspace> {
    let base_ref = canonical_session_base_ref(&request.session_id);
    let fork_base = resolve_fork_base(&repository, &request, branch_existed).await?;
    let (revision, head_ref, base_ref_created) = if branch_existed {
        (
            git_output(
                &repository,
                ["rev-parse", &format!("{session_branch_ref}^{{commit}}")],
            )
            .await
            .context("resolving existing session branch")?,
            None,
            false,
        )
    } else if let Some(revision) = explicit_revision {
        (revision, None, false)
    } else if let Some(base) = &fork_base {
        (base.revision.clone(), None, false)
    } else {
        base::default_revision(&repository, &base_ref).await?
    };

    tokio::fs::create_dir_all(worktree_root)
        .await
        .with_context(|| format!("creating worktree root {}", worktree_root.display()))?;
    if fork_base.is_some() {
        tokio::fs::create_dir_all(fork_marker.parent().expect("marker has a parent"))
            .await
            .context("creating fork marker directory")?;
        tokio::fs::write(&fork_marker, b"")
            .await
            .context("recording fork preparation")?;
    }
    if branch_existed {
        remove_stale_destination_registration(&repository, &destination).await?;
    }
    let added = if branch_existed {
        git_output(
            &repository,
            [
                OsStr::new("worktree"),
                OsStr::new("add"),
                destination.as_os_str(),
                OsStr::new(&session_branch),
            ],
        )
        .await
    } else {
        git_output(
            &repository,
            [
                OsStr::new("worktree"),
                OsStr::new("add"),
                OsStr::new("-b"),
                OsStr::new(&session_branch),
                destination.as_os_str(),
                OsStr::new(&revision),
            ],
        )
        .await
    };
    if let Err(error) = added.with_context(|| {
        format!(
            "creating isolated session worktree {}",
            destination.display()
        )
    }) {
        // The command may have created a branch or a recoverable partial
        // worktree before failing. Preserve both; a retry can prove and reuse
        // them. Only the internal fetched-base ref is disposable here.
        if base_ref_created {
            let _ = git_command(&repository, ["update-ref", "-d", &base_ref]).await;
        }
        return Err(error);
    }
    let validated = async {
        if let Some(base) = &fork_base {
            copy_fork_state(base, &destination).await?;
        }
        let checkout = destination
            .canonicalize()
            .with_context(|| format!("canonicalizing new worktree {}", destination.display()))?;
        let path = checkout
            .join(&relative_path)
            .canonicalize()
            .with_context(|| {
                format!(
                    "canonicalizing selected workspace {} in new worktree {}",
                    relative_path.display(),
                    checkout.display()
                )
            })?;
        if !path.starts_with(&checkout) {
            bail!(
                "selected workspace escapes new session worktree {}",
                checkout.display()
            );
        }
        if fork_base.is_some() {
            tokio::fs::remove_file(&fork_marker)
                .await
                .context("completing fork preparation")?;
        }
        Ok::<_, anyhow::Error>(path)
    }
    .await;
    let path = match validated {
        Ok(value) => value,
        Err(error) => {
            cleanup_failed_creation(
                &repository,
                &destination,
                &base_ref,
                &session_branch_ref,
                base_ref_created,
                !branch_existed,
            )
            .await;
            return Err(error);
        }
    };
    Ok(PreparedWorkspace {
        path: path.display().to_string(),
        source_path: source.display().to_string(),
        revision: Some(revision),
        upstream_ref: head_ref,
        isolated: true,
        created: true,
    })
}

use cowboy_wire::execution_environment::{
    ColocatedBindingV1, ColocatedPendingV1, ColocatedWorkspaceMode, WorkspaceLocation,
};
use cowboy_wire::machine_protocol::{
    MachineWorkspace,
    colocated::{Outcome, Refusal},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    schema: u16,
    session_id: String,
    preparation_id: String,
    worktree_incarnation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    include_uncommitted: Option<bool>,
}

pub(super) fn cleanup_incarnation(bytes: &[u8], id: &str) -> Result<String> {
    let marker: Marker = serde_json::from_slice(bytes)?;
    anyhow::ensure!(
        marker.valid_identity(id)
            && !marker.preparation_id.is_empty()
            && marker.preparation_id.len() <= 256
            && marker
                .preparation_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
            && match marker.base_session_id.as_deref() {
                Some(base) => base != id && validate_session_id(base).is_ok(),
                None => marker.include_uncommitted.is_none(),
            },
        "invalid colocated worktree marker"
    );
    Ok(marker.worktree_incarnation)
}

impl Marker {
    fn matches(&self, pending: &ColocatedPendingV1) -> bool {
        self.valid_identity(&pending.session_id)
            && self.preparation_id == pending.preparation_id
            && self.base_session_id == pending.base_session_id
            && self.include_uncommitted == pending.include_uncommitted
    }

    fn valid_identity(&self, id: &str) -> bool {
        self.schema == 1
            && self.session_id == id
            && self.worktree_incarnation.len() == 32
            && self
                .worktree_incarnation
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
    }
}

pub async fn prepare_colocated(
    pending: &ColocatedPendingV1,
    roots: &WorktreeRoots,
    configured: &[MachineWorkspace],
) -> Outcome {
    prepare_colocated_with_in_place(pending, roots, configured, false).await
}

pub async fn prepare_colocated_with_in_place(
    pending: &ColocatedPendingV1,
    roots: &WorktreeRoots,
    configured: &[MachineWorkspace],
    allow_in_place: bool,
) -> Outcome {
    match prepare_attested(pending, roots, configured, allow_in_place).await {
        Ok(outcome) => outcome,
        Err(code) => Outcome::Refused { code },
    }
}

async fn resolve_colocated_base_worktree(
    pending: &ColocatedPendingV1,
    roots: &WorktreeRoots,
    source: &Path,
    repository: &Path,
) -> std::result::Result<Option<PathBuf>, Refusal> {
    use Refusal::*;
    let Some(base) = pending.base_session_id.as_deref() else {
        return Ok(None);
    };
    validate_session_id(base).map_err(|_| WorktreeConflict)?;
    if base == pending.session_id {
        return Err(WorktreeConflict);
    }
    let root = roots.for_source(base, source).map_err(|_| IoError)?;
    let root = root.canonicalize().map_err(|_| IoError)?;
    let base_path = root.join(base);
    if !base_path.symlink_metadata().map_err(|_| IoError)?.is_dir()
        || base_path.canonicalize().map_err(|_| IoError)? != base_path
        || base_path.starts_with(repository)
        || source.starts_with(&base_path)
        || private_gitdir(&base_path, repository).await.is_none()
    {
        return Err(ForeignWorktree);
    }
    // An interrupted ordinary or colocated fork must not become the base of
    // another session. Its branch and worktree alone do not prove completion.
    ensure_no_fork_marker(&root.join(".forks").join(base))?;
    Ok(Some(base_path))
}

fn ensure_no_fork_marker(marker: &Path) -> std::result::Result<(), Refusal> {
    match marker.symlink_metadata() {
        Ok(_) => Err(Refusal::WorktreeConflict),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Refusal::IoError),
    }
}

/// Keep an interrupted or uncertain creation fenced. A synchronous failure
/// that demonstrably left neither a checkout nor its Git identities may retry.
async fn clear_rolled_back_fork(
    repository: &Path,
    destination: &Path,
    session_id: &str,
    fork_marker: &Path,
) {
    use std::os::unix::ffi::OsStrExt as _;
    if !matches!(destination.symlink_metadata(), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        || !refs::any_session_branch_exists(repository, session_id)
            .await
            .is_ok_and(|exists| !exists)
    {
        return;
    }
    let unregistered = git_command(repository, ["worktree", "list", "--porcelain", "-z"])
        .await
        .is_ok_and(|output| {
            output.status.success()
                && !output.stdout.split(|byte| *byte == 0).any(|record| {
                    record.strip_prefix(b"worktree ") == Some(destination.as_os_str().as_bytes())
                })
        });
    if unregistered {
        let _ = tokio::fs::remove_file(fork_marker).await;
    }
}

async fn prepare_attested(
    pending: &ColocatedPendingV1,
    roots: &WorktreeRoots,
    configured: &[MachineWorkspace],
    allow_in_place: bool,
) -> std::result::Result<Outcome, Refusal> {
    use Refusal::*;
    let io = |_| IoError;
    pending.validate().map_err(|_| WorktreeConflict)?;
    validate_session_id(&pending.session_id).map_err(io)?;
    let source = PathBuf::from(&pending.source_path);
    let workspace = configured
        .iter()
        .find(|workspace| workspace.id == pending.workspace_id)
        .ok_or(WorkspaceNotConfigured)?;
    let canonical = source.canonicalize().map_err(|_| SourceNotCanonical)?;
    if !canonical.is_dir()
        || Path::new(&workspace.canonical_path)
            .canonicalize()
            .ok()
            .as_ref()
            != Some(&canonical)
    {
        return Err(WorkspaceNotConfigured);
    }
    if canonical.as_os_str() != source.as_os_str() {
        return Err(SourceNotCanonical);
    }
    let root = roots.for_source(&pending.session_id, &source).map_err(io)?;
    let _lock = acquire_session_lock(root, &pending.session_id)
        .await
        .map_err(io)?;
    let root = root.canonicalize().map_err(|_| IoError)?;
    let root = root.as_path();
    let fork_marker = root.join(".forks").join(&pending.session_id);
    ensure_no_fork_marker(&fork_marker)?;
    let Some(repository) = git_maybe(&source, ["rev-parse", "--show-toplevel"])
        .await
        .map_err(io)?
    else {
        return prepare_in_place(pending, roots, root, &source, allow_in_place);
    };
    let repository = PathBuf::from(repository)
        .canonicalize()
        .map_err(|_| IoError)?;
    let relative = source
        .strip_prefix(&repository)
        .map_err(|_| SourceNotCanonical)?
        .to_owned();
    let destination = root.join(&pending.session_id);
    let candidate = destination.join(&relative);
    if candidate.starts_with(&source)
        || source.starts_with(&candidate)
        || destination.starts_with(&repository)
    {
        return Err(CwdOverlapsSource);
    }
    let mut created = false;
    let mut branch_existed = false;
    let mut created_branch_ref = canonical_session_branch_ref(&pending.session_id);
    match destination.symlink_metadata() {
        Ok(metadata) if !metadata.is_dir() => return Err(ForeignWorktree),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let resolved = refs::resolve_session_branch(&repository, &pending.session_id)
                .await
                .map_err(|error| match error {
                    refs::DualBranchError::Conflict(_) => WorktreeConflict,
                    refs::DualBranchError::Io(_) => IoError,
                })?;
            branch_existed = resolved.existed;
            created_branch_ref = resolved.branch_ref.clone();
            if pending.base_session_id.is_some() && branch_existed {
                return Err(WorktreeConflict);
            }
            let base_worktree =
                resolve_colocated_base_worktree(pending, roots, &source, &repository).await?;
            let prepared = create_worktree_from_branch(
                PrepareWorkspaceRequest {
                    root: pending.source_path.clone(),
                    session_id: pending.session_id.clone(),
                    base_session_id: pending.base_session_id.clone(),
                    include_uncommitted: pending.include_uncommitted,
                    base_worktree,
                },
                root,
                fork_marker.clone(),
                source.clone(),
                repository.clone(),
                relative.clone(),
                destination.clone(),
                resolved.branch,
                resolved.branch_ref,
                branch_existed,
                None,
            )
            .await;
            let prepared = match prepared {
                Ok(prepared) => prepared,
                Err(_) => {
                    if pending.base_session_id.is_some() {
                        clear_rolled_back_fork(
                            &repository,
                            &destination,
                            &pending.session_id,
                            &fork_marker,
                        )
                        .await;
                    }
                    return Err(IoError);
                }
            };
            created = prepared.created;
            if !prepared.isolated {
                return Err(SharedRoot);
            }
        }
        Err(_) => return Err(IoError),
    }
    let checked = check_checkout(&destination, &repository, &relative, &source).await;
    let (gitdir, cwd) = match checked {
        Ok(paths) => paths,
        Err(code) => {
            if created {
                cleanup_failed_creation(
                    &repository,
                    &destination,
                    &canonical_session_base_ref(&pending.session_id),
                    &created_branch_ref,
                    !branch_existed,
                    !branch_existed,
                )
                .await;
            }
            return Err(code);
        }
    };
    let marker = attest_marker(&gitdir, &destination, &repository, pending, created).await?;
    let workspace = WorkspaceLocation {
        id: pending.workspace_id.clone(),
        worktree_id: pending.session_id.clone(),
        source_path: pending.source_path.clone(),
        cwd: cwd.to_str().ok_or(IoError)?.to_owned(),
    };
    Ok(Outcome::Prepared {
        workspace,
        worktree_incarnation: marker.worktree_incarnation,
        mode: ColocatedWorkspaceMode::Worktree,
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InPlaceMarker {
    schema: u16,
    session_id: String,
    preparation_id: String,
    workspace_id: String,
    source_path: String,
    worktree_incarnation: String,
    // Unlike st_dev (e.g. on ZFS), st_ino survives a Machine reboot.
    ino: u64,
}

const MAX_IN_PLACE_MARKER_BYTES: u64 = 8192;

impl InPlaceMarker {
    fn matches(&self, pending: &ColocatedPendingV1, ino: u64) -> bool {
        self.schema == 1
            && self.session_id == pending.session_id
            && self.preparation_id == pending.preparation_id
            && self.workspace_id == pending.workspace_id
            && self.source_path == pending.source_path
            && self.ino == ino
            && self.worktree_incarnation.len() == 32
            && self
                .worktree_incarnation
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
    }
}

fn ensure_no_git_entry(source: &Path) -> std::result::Result<(), Refusal> {
    match source.join(".git").symlink_metadata() {
        Ok(_) => Err(Refusal::SharedRoot),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Refusal::IoError),
    }
}

fn optional_metadata(path: &Path) -> std::io::Result<Option<std::fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn in_place_marker_dir(root: &Path) -> PathBuf {
    root.join(".colocated-in-place")
}

fn private_marker_dir(metadata: &std::fs::Metadata) -> bool {
    metadata.is_dir() && metadata.mode() & 0o777 == 0o700
}

/// Look in every admitted root, including the previous default after a root
/// move. A retry must never create a second incarnation in a different root.
fn find_in_place_marker(
    roots: &WorktreeRoots,
    session_id: &str,
) -> Result<Option<(PathBuf, InPlaceMarker)>> {
    let mut found = None;
    for root in roots.all() {
        let dir = in_place_marker_dir(root);
        let Some(metadata) = optional_metadata(&dir)? else {
            continue;
        };
        anyhow::ensure!(
            private_marker_dir(&metadata),
            "invalid in-place marker directory"
        );
        let path = dir.join(format!("{session_id}.json"));
        let Some(metadata) = optional_metadata(&path)? else {
            continue;
        };
        anyhow::ensure!(
            found.is_none() && metadata.is_file() && metadata.len() <= MAX_IN_PLACE_MARKER_BYTES,
            "ambiguous or invalid in-place colocated marker"
        );
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        anyhow::ensure!(
            file.metadata()?.is_file(),
            "invalid in-place colocated marker"
        );
        let mut bytes = Vec::new();
        file.take(MAX_IN_PLACE_MARKER_BYTES + 1)
            .read_to_end(&mut bytes)?;
        anyhow::ensure!(
            bytes.len() as u64 <= MAX_IN_PLACE_MARKER_BYTES,
            "oversized in-place colocated marker"
        );
        found = Some((dir, serde_json::from_slice(&bytes)?));
    }
    Ok(found)
}

fn sync_in_place_marker_dir(dir: &Path) -> std::io::Result<()> {
    File::open(dir)?.sync_all()?;
    // The directory itself may have just been created.
    File::open(dir.parent().expect("marker directory has a parent"))?.sync_all()
}

fn prepare_in_place(
    pending: &ColocatedPendingV1,
    roots: &WorktreeRoots,
    root: &Path,
    source: &Path,
    allow_in_place: bool,
) -> std::result::Result<Outcome, Refusal> {
    use Refusal::*;
    ensure_no_git_entry(source)?;
    if !allow_in_place || pending.base_session_id.is_some() {
        return Err(SharedRoot);
    }
    if roots.existing_session(&pending.session_id).is_some() {
        return Err(WorktreeConflict);
    }
    let metadata = source.symlink_metadata().map_err(|_| SourceNotCanonical)?;
    if !metadata.is_dir() || source.canonicalize().ok().as_deref() != Some(source) {
        return Err(SourceNotCanonical);
    }
    let marker =
        match find_in_place_marker(roots, &pending.session_id).map_err(|_| WorktreeConflict)? {
            Some((dir, marker)) => {
                if !marker.matches(pending, metadata.ino()) {
                    return Err(WorktreeConflict);
                }
                sync_in_place_marker_dir(&dir).map_err(|_| IoError)?;
                marker
            }
            None => create_in_place_marker(root, pending, metadata.ino())?,
        };
    Ok(Outcome::Prepared {
        workspace: WorkspaceLocation {
            id: pending.workspace_id.clone(),
            worktree_id: pending.session_id.clone(),
            source_path: pending.source_path.clone(),
            cwd: pending.source_path.clone(),
        },
        worktree_incarnation: marker.worktree_incarnation,
        mode: ColocatedWorkspaceMode::InPlaceNonGit,
    })
}

fn create_in_place_marker(
    root: &Path,
    pending: &ColocatedPendingV1,
    ino: u64,
) -> std::result::Result<InPlaceMarker, Refusal> {
    use Refusal::*;
    use std::os::unix::fs::DirBuilderExt as _;
    let dir = in_place_marker_dir(root);
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(IoError),
    }
    if !private_marker_dir(&dir.symlink_metadata().map_err(|_| IoError)?) {
        return Err(WorktreeConflict);
    }
    let marker = InPlaceMarker {
        schema: 1,
        session_id: pending.session_id.clone(),
        preparation_id: pending.preparation_id.clone(),
        workspace_id: pending.workspace_id.clone(),
        source_path: pending.source_path.clone(),
        worktree_incarnation: format!("{:032x}", rand::random::<u128>()),
        ino,
    };
    let temp = tempfile::NamedTempFile::new_in(&dir).map_err(|_| IoError)?;
    serde_json::to_writer(temp.as_file(), &marker).map_err(|_| IoError)?;
    if temp.as_file().metadata().map_err(|_| IoError)?.len() > MAX_IN_PLACE_MARKER_BYTES {
        return Err(WorktreeConflict);
    }
    temp.as_file().sync_all().map_err(|_| IoError)?;
    temp.persist_noclobber(dir.join(format!("{}.json", pending.session_id)))
        .map_err(|_| IoError)?;
    sync_in_place_marker_dir(&dir).map_err(|_| IoError)?;
    Ok(marker)
}

/// Permanent deletion reclaims the attestation, never the shared workspace.
pub fn remove_in_place_marker(roots: &WorktreeRoots, session_id: &str) {
    if validate_session_id(session_id).is_err() {
        return;
    }
    for root in roots.all() {
        let dir = in_place_marker_dir(root);
        // Do not traverse a substituted marker-directory symlink.
        if !dir
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_dir())
        {
            continue;
        }
        let path = dir.join(format!("{session_id}.json"));
        if path
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_file())
            && let Err(error) =
                std::fs::remove_file(&path).and_then(|()| File::open(&dir)?.sync_all())
        {
            tracing::warn!(session_id, %error, "could not remove in-place colocated marker");
        }
    }
}

async fn check_checkout(
    destination: &Path,
    repository: &Path,
    relative: &Path,
    source: &Path,
) -> std::result::Result<(PathBuf, PathBuf), Refusal> {
    use Refusal::*;
    let checkout = destination.canonicalize().map_err(|_| IoError)?;
    if checkout != destination {
        return Err(ForeignWorktree);
    }
    let gitdir = private_gitdir(&checkout, repository)
        .await
        .ok_or(ForeignWorktree)?;
    let cwd = checkout
        .join(relative)
        .canonicalize()
        .map_err(|_| IoError)?;
    if !cwd.starts_with(&checkout) || !cwd.is_dir() {
        return Err(ForeignWorktree);
    }
    if cwd.starts_with(source) || source.starts_with(&cwd) {
        return Err(CwdOverlapsSource);
    }
    Ok((gitdir, cwd))
}

/// Synchronous read-only entry check for an in-place non-Git colocated binding
/// at Machine ingress (`reject_untrusted_workspace`). Full async launch
/// verification (`verify_colocated_launch`) still runs before worker spawn and
/// additionally checks ancestor `.git` via `git rev-parse`.
pub fn verify_in_place_entry(
    binding: &ColocatedBindingV1,
    roots: &WorktreeRoots,
    configured: &[MachineWorkspace],
) -> bool {
    if binding.mode != ColocatedWorkspaceMode::InPlaceNonGit || binding.validate().is_err() {
        return false;
    }
    let pending = &binding.pending;
    if validate_session_id(&pending.session_id).is_err() {
        return false;
    }
    let source = PathBuf::from(&pending.source_path);
    let cwd = PathBuf::from(&binding.workspace.cwd);
    let Some(workspace) = configured
        .iter()
        .find(|workspace| workspace.id == pending.workspace_id)
    else {
        return false;
    };
    if Path::new(&workspace.canonical_path).canonicalize().ok() != Some(source.clone()) {
        return false;
    }
    let Ok(metadata) = source.symlink_metadata() else {
        return false;
    };
    if !metadata.is_dir()
        || source.canonicalize().ok() != Some(source.clone())
        || cwd != source
        || ensure_no_git_entry(&source).is_err()
    {
        return false;
    }
    let Ok(Some((_, observed))) = find_in_place_marker(roots, &pending.session_id) else {
        return false;
    };
    observed.matches(pending, metadata.ino())
        && observed.worktree_incarnation == binding.worktree_incarnation
}

/// Read-only validation of the exact attestation before every fresh worker
/// spawn, including replacement after a reset or a Machine restart.
/// A missing/replaced worktree is not permission to create a new one.
pub async fn verify_colocated_launch(
    binding: &ColocatedBindingV1,
    roots: &WorktreeRoots,
    configured: Option<&[MachineWorkspace]>,
) -> Result<()> {
    binding.validate().map_err(anyhow::Error::msg)?;
    let pending = &binding.pending;
    validate_session_id(&pending.session_id)?;
    let source = PathBuf::from(&pending.source_path);
    let cwd = PathBuf::from(&binding.workspace.cwd);
    if binding.mode == ColocatedWorkspaceMode::InPlaceNonGit {
        return verify_in_place_launch(binding, roots, configured, &source, &cwd).await;
    }
    let root = roots
        .existing_session(&pending.session_id)
        .context("colocated worktree is missing")?;
    let checkout = root.canonicalize()?.join(&pending.session_id);
    anyhow::ensure!(
        source.canonicalize()? == source
            && checkout.symlink_metadata()?.is_dir()
            && checkout.canonicalize()? == checkout
            && cwd.is_dir()
            && cwd.canonicalize()? == cwd
            && cwd.starts_with(&checkout),
        "colocated worktree was replaced"
    );
    let repository = PathBuf::from(git_output(&source, ["rev-parse", "--show-toplevel"]).await?)
        .canonicalize()?;
    let relative = source.strip_prefix(&repository)?;
    anyhow::ensure!(
        checkout.join(relative).canonicalize()? == cwd,
        "colocated worktree cwd differs from its attestation"
    );
    let gitdir = private_gitdir(&checkout, &repository)
        .await
        .context("colocated worktree registration differs from its attestation")?;
    let marker = gitdir.join("cowboy-colocated.json");
    let metadata = marker.symlink_metadata()?;
    anyhow::ensure!(
        metadata.is_file() && metadata.len() <= 8192,
        "invalid colocated worktree marker"
    );
    let observed: Marker = serde_json::from_slice(&std::fs::read(marker)?)?;
    anyhow::ensure!(
        observed.matches(pending) && observed.worktree_incarnation == binding.worktree_incarnation,
        "colocated worktree incarnation differs from its attestation"
    );
    Ok(())
}

async fn verify_in_place_launch(
    binding: &ColocatedBindingV1,
    roots: &WorktreeRoots,
    configured: Option<&[MachineWorkspace]>,
    source: &Path,
    cwd: &Path,
) -> Result<()> {
    let pending = &binding.pending;
    let configured =
        configured.context("configured workspaces unavailable for in-place colocated launch")?;
    let workspace = configured
        .iter()
        .find(|workspace| workspace.id == pending.workspace_id)
        .context("in-place colocated workspace is no longer configured")?;
    anyhow::ensure!(
        Path::new(&workspace.canonical_path).canonicalize()? == source,
        "in-place colocated workspace registration changed"
    );
    let metadata = source.symlink_metadata()?;
    anyhow::ensure!(
        metadata.is_dir() && source.canonicalize()? == source && cwd == source,
        "in-place colocated source was replaced"
    );
    anyhow::ensure!(
        ensure_no_git_entry(source).is_ok()
            && git_maybe(source, ["rev-parse", "--show-toplevel"])
                .await?
                .is_none(),
        "in-place colocated source is no longer non-Git"
    );
    let (_, observed) = find_in_place_marker(roots, &pending.session_id)?
        .context("in-place colocated marker is missing")?;
    anyhow::ensure!(
        observed.matches(pending, metadata.ino())
            && observed.worktree_incarnation == binding.worktree_incarnation,
        "in-place colocated incarnation differs from its attestation"
    );
    Ok(())
}

async fn private_gitdir(checkout: &Path, repository: &Path) -> Option<PathBuf> {
    async fn resolve(path: &Path, flag: &str) -> Option<PathBuf> {
        PathBuf::from(
            git_output(path, ["rev-parse", "--path-format=absolute", flag])
                .await
                .ok()?,
        )
        .canonicalize()
        .ok()
    }
    if resolve(checkout, "--show-toplevel").await?.as_path() != checkout {
        return None;
    }
    let common = resolve(repository, "--git-common-dir").await?;
    if resolve(checkout, "--git-common-dir").await? != common {
        return None;
    }
    let gitdir = resolve(checkout, "--git-dir").await?;
    if gitdir.parent() != Some(common.join("worktrees").as_path()) {
        return None;
    }
    let back_pointer = tokio::fs::read_to_string(gitdir.join("gitdir"))
        .await
        .ok()?;
    let registration = gitdir.join(back_pointer.trim_end()).canonicalize().ok()?;
    (registration == checkout.join(".git")).then_some(gitdir)
}

async fn attest_marker(
    gitdir: &Path,
    checkout: &Path,
    repository: &Path,
    pending: &ColocatedPendingV1,
    created: bool,
) -> std::result::Result<Marker, Refusal> {
    use Refusal::*;
    refs::ensure_no_conflicting_dual_branch(repository, &pending.session_id)
        .await
        .map_err(|error| match error {
            refs::DualBranchError::Conflict(_) => WorktreeConflict,
            refs::DualBranchError::Io(_) => IoError,
        })?;
    let path = gitdir.join("cowboy-colocated.json");
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() && metadata.len() <= 8192 => {
            let bytes = std::fs::read(path).map_err(|_| IoError)?;
            let marker: Marker = serde_json::from_slice(&bytes).map_err(|_| WorktreeConflict)?;
            if !marker.matches(pending) {
                return Err(WorktreeConflict);
            }
            // A previous response may have been lost after rename but before sync.
            File::open(gitdir)
                .and_then(|dir| dir.sync_all())
                .map_err(|_| IoError)?;
            return Ok(marker);
        }
        Ok(_) => return Err(WorktreeConflict),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(IoError),
    }
    if !current_branch(checkout)
        .await
        .map_err(|_| IoError)?
        .as_deref()
        .is_some_and(|branch| is_session_branch_for(branch, &pending.session_id))
    {
        return Err(WorktreeConflict);
    }
    if pending.base_session_id.is_some() {
        if !created {
            return Err(WorktreeConflict);
        }
    } else if !git_output(checkout, ["status", "--porcelain", "--untracked-files=all"])
        .await
        .map_err(|_| IoError)?
        .is_empty()
    {
        return Err(WorktreeConflict);
    }
    let marker = Marker {
        schema: 1,
        session_id: pending.session_id.clone(),
        preparation_id: pending.preparation_id.clone(),
        worktree_incarnation: format!("{:032x}", rand::random::<u128>()),
        base_session_id: pending.base_session_id.clone(),
        include_uncommitted: pending.include_uncommitted,
    };
    write_worktree_marker(gitdir, &marker)?;
    Ok(marker)
}

fn write_worktree_marker(gitdir: &Path, marker: &Marker) -> std::result::Result<(), Refusal> {
    use Refusal::IoError;
    let temp = tempfile::NamedTempFile::new_in(gitdir).map_err(|_| IoError)?;
    serde_json::to_writer(temp.as_file(), marker).map_err(|_| IoError)?;
    temp.as_file().sync_all().map_err(|_| IoError)?;
    temp.persist_noclobber(gitdir.join("cowboy-colocated.json"))
        .map_err(|_| IoError)?;
    File::open(gitdir)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| IoError)
}

#[cfg(test)]
#[tokio::test]
async fn colocated_attestation_replays_under_the_worktree_lock() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir(&source).unwrap();
    git_output(&source, ["init"]).await.unwrap();
    git_output(
        &source,
        [
            "-c",
            "user.name=Cowboy",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ],
    )
    .await
    .unwrap();
    let roots = WorktreeRoots::single(temp.path().join("worktrees"));
    let workspace = MachineWorkspace {
        id: "repo".into(),
        display_name: "repo".into(),
        canonical_path: source.to_str().unwrap().into(),
    };
    let configured = [workspace];
    let mut pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "first",
        "session_id": "session", "machine_id": "machine", "workspace_id": "repo",
        "source_path": source, "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e"
    }))
    .unwrap();
    let nested = WorktreeRoots::single(source.join("worktrees"));
    assert_eq!(
        prepare_colocated(&pending, &nested, &configured).await,
        Outcome::Refused {
            code: Refusal::CwdOverlapsSource
        }
    );
    assert!(!nested.primary().join(&pending.session_id).exists());
    assert!(
        !refs::any_session_branch_exists(&source, "session")
            .await
            .unwrap()
    );

    let mut missing = pending.clone();
    missing.workspace_id = "missing".into();
    missing.source_path = source.join("absent").display().to_string();
    assert_eq!(
        prepare_colocated(&missing, &roots, &configured).await,
        Outcome::Refused {
            code: Refusal::WorkspaceNotConfigured
        }
    );
    let mut alias = configured.clone();
    let alias_path = temp.path().join("source-alias");
    std::os::unix::fs::symlink(&source, &alias_path).unwrap();
    alias[0].canonical_path = alias_path.display().to_string();
    let mut unresolved = pending.clone();
    unresolved.source_path = alias[0].canonical_path.clone();
    assert_eq!(
        prepare_colocated(&unresolved, &roots, &alias).await,
        Outcome::Refused {
            code: Refusal::SourceNotCanonical
        }
    );

    let (first, replay) = tokio::join!(
        prepare_colocated(&pending, &roots, &configured),
        prepare_colocated(&pending, &roots, &alias),
    );
    assert_eq!(first, replay);
    let Outcome::Prepared {
        workspace,
        worktree_incarnation,
        mode: ColocatedWorkspaceMode::Worktree,
    } = first
    else {
        panic!("expected prepared worktree");
    };
    let binding = pending.finalize(workspace, worktree_incarnation).unwrap();
    verify_colocated_launch(&binding, &roots, None)
        .await
        .unwrap();
    // Normal native edits do not invalidate an attested worktree.
    std::fs::write(
        Path::new(&binding.workspace.cwd).join("modified"),
        "local edit",
    )
    .unwrap();
    verify_colocated_launch(&binding, &roots, None)
        .await
        .unwrap();
    let mut stale = binding.clone();
    stale.worktree_incarnation = "wrong-incarnation".into();
    assert!(verify_colocated_launch(&stale, &roots, None).await.is_err());
    let mut other = binding.clone();
    other.workspace.cwd = source.display().to_string();
    assert!(verify_colocated_launch(&other, &roots, None).await.is_err());
    let gitdir = git_output(
        Path::new(&binding.workspace.cwd),
        ["rev-parse", "--absolute-git-dir"],
    )
    .await
    .unwrap();
    std::fs::remove_file(Path::new(&gitdir).join("cowboy-colocated.json")).unwrap();
    assert!(
        verify_colocated_launch(&binding, &roots, None)
            .await
            .is_err()
    );
    pending.preparation_id = "second".into();
    assert_eq!(
        prepare_colocated(&pending, &roots, &configured).await,
        Outcome::Refused {
            code: Refusal::WorktreeConflict
        }
    );
}

#[cfg(test)]
#[tokio::test]
async fn colocated_fork_copies_source_worktree_and_attests_replay() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir(&source).unwrap();
    git_output(&source, ["init"]).await.unwrap();
    std::fs::write(source.join("tracked.txt"), "initial\n").unwrap();
    git_output(&source, ["add", "tracked.txt"]).await.unwrap();
    git_output(
        &source,
        [
            "-c",
            "user.name=Cowboy",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "initial",
        ],
    )
    .await
    .unwrap();
    let legacy = temp.path().join("legacy-worktrees");
    let roots = WorktreeRoots::moved(temp.path().join("worktrees"), legacy.clone());
    let configured = [MachineWorkspace {
        id: "repo".into(),
        display_name: "repo".into(),
        canonical_path: source.to_str().unwrap().into(),
    }];

    // Prepare a source session worktree with a commit, dirty tracked file, and untracked file.
    let base_prepared = prepare(
        PrepareWorkspaceRequest {
            root: source.to_str().unwrap().into(),
            session_id: "sess-base".into(),
            base_session_id: None,
            include_uncommitted: None,
            base_worktree: None,
        },
        &legacy,
    )
    .await
    .unwrap();
    let base_dir = PathBuf::from(&base_prepared.path);
    std::fs::write(base_dir.join("committed.txt"), "from-base-commit\n").unwrap();
    git_output(&base_dir, ["add", "committed.txt"])
        .await
        .unwrap();
    git_output(
        &base_dir,
        [
            "-c",
            "user.name=Cowboy",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-m",
            "base commit",
        ],
    )
    .await
    .unwrap();
    std::fs::write(base_dir.join("tracked.txt"), "dirty-edit\n").unwrap();
    std::fs::write(base_dir.join("untracked.txt"), "scratch\n").unwrap();

    // Default fork copies both committed and uncommitted state and replays idempotently.
    let child_pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "prep-child",
        "session_id": "sess-child", "machine_id": "machine", "workspace_id": "repo",
        "source_path": source, "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
        "base_session_id": "sess-base"
    }))
    .unwrap();
    let first = prepare_colocated(&child_pending, &roots, &configured).await;
    let replay = prepare_colocated(&child_pending, &roots, &configured).await;
    assert_eq!(first, replay);
    let Outcome::Prepared {
        workspace,
        worktree_incarnation,
        mode: ColocatedWorkspaceMode::Worktree,
    } = first
    else {
        panic!("expected prepared forked colocated worktree, got {first:?}");
    };
    let child_dir = PathBuf::from(&workspace.cwd);
    assert_eq!(
        std::fs::read_to_string(child_dir.join("committed.txt")).unwrap(),
        "from-base-commit\n"
    );
    assert_eq!(
        std::fs::read_to_string(child_dir.join("tracked.txt")).unwrap(),
        "dirty-edit\n"
    );
    assert_eq!(
        std::fs::read_to_string(child_dir.join("untracked.txt")).unwrap(),
        "scratch\n"
    );
    let binding = child_pending
        .finalize(workspace, worktree_incarnation)
        .unwrap();
    verify_colocated_launch(&binding, &roots, None)
        .await
        .unwrap();

    // A retry is identity-based, not another snapshot of a changing source.
    std::fs::write(base_dir.join("tracked.txt"), "later edit\n").unwrap();
    assert_eq!(
        prepare_colocated(&child_pending, &roots, &configured).await,
        replay
    );
    assert_eq!(
        std::fs::read_to_string(child_dir.join("tracked.txt")).unwrap(),
        "dirty-edit\n"
    );
    let mut changed = binding.clone();
    changed.pending.include_uncommitted = Some(false);
    assert!(
        verify_colocated_launch(&changed, &roots, None)
            .await
            .is_err()
    );
    assert_eq!(
        prepare_colocated(&changed.pending, &roots, &configured).await,
        Outcome::Refused {
            code: Refusal::WorktreeConflict
        }
    );
    changed.pending.include_uncommitted = None;
    changed.pending.base_session_id = Some("different-base".into());
    assert_eq!(
        prepare_colocated(&changed.pending, &roots, &configured).await,
        Outcome::Refused {
            code: Refusal::WorktreeConflict
        }
    );

    // A finalized colocated worktree can itself be the source of a fork.
    let mut grandchild = child_pending.clone();
    grandchild.session_id = "sess-grandchild".into();
    grandchild.preparation_id = "prep-grandchild".into();
    grandchild.base_session_id = Some(child_pending.session_id.clone());
    let Outcome::Prepared {
        workspace,
        worktree_incarnation,
        mode: ColocatedWorkspaceMode::Worktree,
    } = prepare_colocated(&grandchild, &roots, &configured).await
    else {
        panic!("expected a copy of the finalized colocated source");
    };
    let grandchild = grandchild
        .finalize(workspace, worktree_incarnation)
        .unwrap();
    verify_colocated_launch(&grandchild, &roots, None)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(Path::new(&grandchild.workspace.cwd).join("tracked.txt")).unwrap(),
        "dirty-edit\n"
    );
    assert_eq!(
        std::fs::read_to_string(Path::new(&grandchild.workspace.cwd).join("untracked.txt"))
            .unwrap(),
        "scratch\n"
    );

    // Head-only fork copies commits and omits uncommitted/untracked changes.
    let head_only_pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "prep-head",
        "session_id": "sess-head-only", "machine_id": "machine", "workspace_id": "repo",
        "source_path": source, "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
        "base_session_id": "sess-base", "include_uncommitted": false
    }))
    .unwrap();
    let Outcome::Prepared {
        workspace: head_ws,
        worktree_incarnation: head_inc,
        mode: ColocatedWorkspaceMode::Worktree,
    } = prepare_colocated(&head_only_pending, &roots, &configured).await
    else {
        panic!("expected prepared head-only colocated worktree");
    };
    let head_dir = PathBuf::from(&head_ws.cwd);
    assert_eq!(
        std::fs::read_to_string(head_dir.join("committed.txt")).unwrap(),
        "from-base-commit\n"
    );
    assert_eq!(
        std::fs::read_to_string(head_dir.join("tracked.txt")).unwrap(),
        "initial\n"
    );
    assert!(!head_dir.join("untracked.txt").exists());
    let head_binding = head_only_pending.finalize(head_ws, head_inc).unwrap();
    verify_colocated_launch(&head_binding, &roots, None)
        .await
        .unwrap();

    // A pre-existing branch must fail closed rather than silently skipping the fork base.
    git_output(&source, ["branch", "cowboy/sess-stale-branch"])
        .await
        .unwrap();
    let stale_branch_pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "prep-stale",
        "session_id": "sess-stale-branch", "machine_id": "machine", "workspace_id": "repo",
        "source_path": source, "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
        "base_session_id": "sess-base"
    }))
    .unwrap();
    assert_eq!(
        prepare_colocated(&stale_branch_pending, &roots, &configured).await,
        Outcome::Refused {
            code: Refusal::WorktreeConflict
        }
    );
    assert!(
        !roots
            .primary()
            .join(&stale_branch_pending.session_id)
            .exists()
    );
    assert!(
        git_ref_exists(&source, "refs/heads/cowboy/sess-stale-branch")
            .await
            .unwrap()
    );

    // An existing unmarked worktree cannot be attested as a fork on retry.
    let child_gitdir = git_output(&child_dir, ["rev-parse", "--absolute-git-dir"])
        .await
        .unwrap();
    std::fs::remove_file(Path::new(&child_gitdir).join("cowboy-colocated.json")).unwrap();
    assert_eq!(
        prepare_colocated(&child_pending, &roots, &configured).await,
        Outcome::Refused {
            code: Refusal::WorktreeConflict
        }
    );

    // A missing base worktree refuses cleanly without creating the destination.
    let missing_base_pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "prep-missing",
        "session_id": "sess-missing-base", "machine_id": "machine", "workspace_id": "repo",
        "source_path": source, "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
        "base_session_id": "sess-absent"
    }))
    .unwrap();
    assert_eq!(
        prepare_colocated(&missing_base_pending, &roots, &configured).await,
        Outcome::Refused {
            code: Refusal::IoError
        }
    );
    assert!(!roots.primary().join("sess-missing-base").exists());
    assert!(
        !refs::any_session_branch_exists(&source, "sess-missing-base")
            .await
            .unwrap()
    );

    // Only a real, private Git registration under an allowed root is a base.
    let mut invalid_base = missing_base_pending;
    invalid_base.base_session_id = Some("sess-link".into());
    std::os::unix::fs::symlink(&base_dir, roots.primary().join("sess-link")).unwrap();
    assert_eq!(
        prepare_colocated(&invalid_base, &roots, &configured).await,
        Outcome::Refused {
            code: Refusal::ForeignWorktree
        }
    );
    invalid_base.base_session_id = Some("sess-unregistered".into());
    std::fs::create_dir(roots.primary().join("sess-unregistered")).unwrap();
    assert_eq!(
        prepare_colocated(&invalid_base, &roots, &configured).await,
        Outcome::Refused {
            code: Refusal::ForeignWorktree
        }
    );
    invalid_base.base_session_id = Some("sess-base".into());
    std::fs::create_dir_all(legacy.join(".forks")).unwrap();
    std::fs::write(legacy.join(".forks/sess-base"), b"").unwrap();
    assert_eq!(
        prepare_colocated(&invalid_base, &roots, &configured).await,
        Outcome::Refused {
            code: Refusal::WorktreeConflict
        }
    );
    assert!(!roots.primary().join(&invalid_base.session_id).exists());
    assert!(
        !refs::any_session_branch_exists(&source, "sess-missing-base")
            .await
            .unwrap()
    );
}

#[cfg(test)]
#[tokio::test]
async fn colocated_fork_clean_rollback_can_retry_after_the_base_is_fixed() {
    let temp = tempfile::tempdir().unwrap();
    let repository = temp.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir(&repository).unwrap();
    git_output(&repository, ["init"]).await.unwrap();
    git_output(&repository, ["config", "user.name", "Cowboy"])
        .await
        .unwrap();
    git_output(&repository, ["config", "user.email", "test@example.com"])
        .await
        .unwrap();
    let source = repository.join("selected");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("file.txt"), "initial\n").unwrap();
    git_output(&repository, ["add", "."]).await.unwrap();
    git_output(&repository, ["commit", "-m", "initial"])
        .await
        .unwrap();
    let roots = WorktreeRoots::single(temp.path().join("worktrees"));
    let configured = [MachineWorkspace {
        id: "repo".into(),
        display_name: "Selected project".into(),
        canonical_path: source.to_str().unwrap().into(),
    }];
    prepare(
        PrepareWorkspaceRequest {
            root: source.to_str().unwrap().into(),
            session_id: "sess-base".into(),
            ..Default::default()
        },
        roots.primary(),
    )
    .await
    .unwrap();
    let base = roots.primary().join("sess-base");
    // The requested project still exists in the stable checkout, but its
    // directory has been removed on the source session's committed branch.
    git_output(&base, ["rm", "-r", "selected"]).await.unwrap();
    git_output(&base, ["commit", "-m", "remove selected"])
        .await
        .unwrap();
    let pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "prep",
        "session_id": "sess-child", "machine_id": "machine", "workspace_id": "repo",
        "source_path": source, "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
        "base_session_id": "sess-base", "include_uncommitted": false
    }))
    .unwrap();
    assert_eq!(
        prepare_colocated(&pending, &roots, &configured).await,
        Outcome::Refused {
            code: Refusal::IoError
        }
    );
    assert!(!roots.primary().join("sess-child").exists());
    assert!(
        !refs::any_session_branch_exists(&repository, "sess-child")
            .await
            .unwrap()
    );
    assert!(!roots.primary().join(".forks/sess-child").exists());
    assert!(!base.join("selected").exists());
    assert!(source.join("file.txt").is_file());

    git_output(&base, ["revert", "--no-edit", "HEAD"])
        .await
        .unwrap();
    let Outcome::Prepared {
        workspace,
        worktree_incarnation,
        mode: ColocatedWorkspaceMode::Worktree,
    } = prepare_colocated(&pending, &roots, &configured).await
    else {
        panic!("expected a prepared fork after the source is fixed");
    };
    let binding = pending.finalize(workspace, worktree_incarnation).unwrap();
    verify_colocated_launch(&binding, &roots, None)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(Path::new(&binding.workspace.cwd).join("file.txt")).unwrap(),
        "initial\n"
    );
}

#[cfg(test)]
mod in_place_tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    struct Fixture {
        temp: tempfile::TempDir,
        source: PathBuf,
        roots: WorktreeRoots,
        configured: [MachineWorkspace; 1],
        pending: ColocatedPendingV1,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let source = temp.path().canonicalize().unwrap().join("stable/project");
            std::fs::create_dir_all(&source).unwrap();
            std::fs::write(source.join("shared.txt"), b"keep").unwrap();
            let roots =
                WorktreeRoots::moved(temp.path().join("worktrees"), temp.path().join("legacy"));
            let configured = [MachineWorkspace {
                id: "project".into(),
                display_name: "Shared project".into(),
                canonical_path: source.to_str().unwrap().into(),
            }];
            let pending = serde_json::from_value(serde_json::json!({
                "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "prep",
                "session_id": "sess-in-place", "machine_id": "hawk", "workspace_id": "project",
                "source_path": source, "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e"
            }))
            .unwrap();
            Self {
                temp,
                source,
                roots,
                configured,
                pending,
            }
        }

        fn marker(&self) -> PathBuf {
            in_place_marker_dir(self.roots.primary()).join("sess-in-place.json")
        }

        async fn prepare(&self) -> Outcome {
            prepare_colocated_with_in_place(&self.pending, &self.roots, &self.configured, true)
                .await
        }

        fn finalize(&self, outcome: Outcome) -> ColocatedBindingV1 {
            let Outcome::Prepared {
                workspace,
                worktree_incarnation,
                mode: ColocatedWorkspaceMode::InPlaceNonGit,
            } = outcome
            else {
                panic!("expected in-place preparation: {outcome:?}");
            };
            self.pending
                .finalize_with_mode(
                    workspace,
                    worktree_incarnation,
                    ColocatedWorkspaceMode::InPlaceNonGit,
                )
                .unwrap()
        }

        async fn finalized(&self) -> ColocatedBindingV1 {
            self.finalize(self.prepare().await)
        }

        async fn verify(&self, binding: &ColocatedBindingV1) -> Result<()> {
            verify_colocated_launch(binding, &self.roots, Some(&self.configured)).await
        }

        fn assert_source_untouched(&self) {
            assert_eq!(
                std::fs::read(self.source.join("shared.txt")).unwrap(),
                b"keep"
            );
            assert_eq!(std::fs::read_dir(&self.source).unwrap().count(), 1);
        }
    }

    #[tokio::test]
    async fn colocated_in_place_attestation_replays_and_survives_a_root_move() {
        let f = Fixture::new();
        assert_eq!(
            prepare_colocated(&f.pending, &f.roots, &f.configured).await,
            Outcome::Refused {
                code: Refusal::SharedRoot
            }
        );
        assert!(!f.marker().exists());
        let (first, replay) = tokio::join!(f.prepare(), f.prepare());
        assert_eq!(first, replay);
        let binding = f.finalize(first.clone());
        assert_eq!(binding.workspace.cwd, f.pending.source_path);
        assert_eq!(binding.workspace.worktree_id, f.pending.session_id);
        assert!(!binding.workspace.is_isolated_for(&f.pending.session_id));
        assert!(f.roots.existing_session(&f.pending.session_id).is_none());
        f.assert_source_untouched();

        let path = f.marker();
        let marker: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            marker,
            serde_json::json!({
                "schema": 1,
                "session_id": f.pending.session_id,
                "preparation_id": f.pending.preparation_id,
                "workspace_id": f.pending.workspace_id,
                "source_path": f.pending.source_path,
                "worktree_incarnation": binding.worktree_incarnation,
                "ino": f.source.symlink_metadata().unwrap().ino(),
            })
        );
        assert_eq!(
            path.parent().unwrap().symlink_metadata().unwrap().mode() & 0o777,
            0o700
        );
        assert_eq!(path.symlink_metadata().unwrap().mode() & 0o777, 0o600);
        f.verify(&binding).await.unwrap();
        std::fs::write(f.source.join("shared.txt"), b"normal native edit").unwrap();
        f.verify(&binding).await.unwrap();
        assert_eq!(f.prepare().await, first);

        let moved = WorktreeRoots::moved(f.temp.path().join("moved"), f.roots.primary().into());
        verify_colocated_launch(&binding, &moved, Some(&f.configured))
            .await
            .unwrap();
        assert_eq!(
            prepare_colocated_with_in_place(&f.pending, &moved, &f.configured, true).await,
            first,
        );
        assert!(!in_place_marker_dir(moved.primary()).exists());
    }

    #[tokio::test]
    async fn colocated_in_place_preparation_requires_registered_real_source_and_no_fork() {
        let mut f = Fixture::new();
        assert_eq!(
            prepare_colocated_with_in_place(&f.pending, &f.roots, &[], true).await,
            Outcome::Refused {
                code: Refusal::WorkspaceNotConfigured
            }
        );
        let mut wrong = f.configured.clone();
        wrong[0].canonical_path = f.temp.path().to_str().unwrap().into();
        assert_eq!(
            prepare_colocated_with_in_place(&f.pending, &f.roots, &wrong, true).await,
            Outcome::Refused {
                code: Refusal::WorkspaceNotConfigured
            }
        );
        let mut invalid = f.pending.clone();
        invalid.session_id = "../outside".into();
        assert_eq!(
            prepare_colocated_with_in_place(&invalid, &f.roots, &f.configured, true).await,
            Outcome::Refused {
                code: Refusal::WorktreeConflict
            }
        );

        let alias = f.temp.path().join("alias");
        symlink(&f.source, &alias).unwrap();
        invalid = f.pending.clone();
        invalid.source_path = alias.to_str().unwrap().into();
        assert_eq!(
            prepare_colocated_with_in_place(&invalid, &f.roots, &f.configured, true).await,
            Outcome::Refused {
                code: Refusal::SourceNotCanonical
            }
        );
        f.pending.base_session_id = Some("parent".into());
        assert_eq!(
            f.prepare().await,
            Outcome::Refused {
                code: Refusal::SharedRoot
            }
        );
        f.pending.base_session_id = None;
        let legacy_checkout = f.roots.all().nth(1).unwrap().join(&f.pending.session_id);
        std::fs::create_dir_all(&legacy_checkout).unwrap();
        assert_eq!(
            f.prepare().await,
            Outcome::Refused {
                code: Refusal::WorktreeConflict
            }
        );
        std::fs::remove_dir(&legacy_checkout).unwrap();
        let fork = f.roots.primary().join(".forks").join(&f.pending.session_id);
        std::fs::create_dir_all(fork.parent().unwrap()).unwrap();
        std::fs::write(&fork, []).unwrap();
        assert_eq!(
            f.prepare().await,
            Outcome::Refused {
                code: Refusal::WorktreeConflict
            }
        );
        std::fs::remove_file(fork).unwrap();
        assert!(!f.marker().exists());

        // A registered alias may resolve to the same canonical source.
        f.configured[0].canonical_path = alias.to_str().unwrap().into();
        let binding = f.finalized().await;
        f.verify(&binding).await.unwrap();
        f.assert_source_untouched();
    }

    #[tokio::test]
    async fn colocated_in_place_never_falls_back_from_a_git_probe_or_git_worktree_failure() {
        let f = Fixture::new();
        let git_entry = f.source.join(".git");
        std::fs::create_dir(&git_entry).unwrap();
        assert_eq!(
            f.prepare().await,
            Outcome::Refused {
                code: Refusal::SharedRoot
            }
        );
        std::fs::remove_dir(&git_entry).unwrap();
        symlink(f.source.join("missing"), &git_entry).unwrap();
        assert!(matches!(f.prepare().await, Outcome::Refused { .. }));
        std::fs::remove_file(&git_entry).unwrap();
        std::fs::write(&git_entry, b"not a gitfile").unwrap();
        assert!(matches!(f.prepare().await, Outcome::Refused { .. }));
        std::fs::remove_file(&git_entry).unwrap();

        // The selected project is a child of a real repository with no initial
        // commit. Worktree creation fails instead of running in the repository.
        let repo = f.source.parent().unwrap();
        git_output(repo, ["init"]).await.unwrap();
        assert_eq!(
            f.prepare().await,
            Outcome::Refused {
                code: Refusal::IoError
            }
        );
        assert!(!f.marker().exists());
        git_output(repo, ["add", "project/shared.txt"])
            .await
            .unwrap();
        git_output(
            repo,
            [
                "-c",
                "user.name=Cowboy",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                "initial",
            ],
        )
        .await
        .unwrap();
        let overlapping = WorktreeRoots::single(repo.join("worktrees"));
        assert_eq!(
            prepare_colocated_with_in_place(&f.pending, &overlapping, &f.configured, true).await,
            Outcome::Refused {
                code: Refusal::CwdOverlapsSource
            }
        );
        assert!(!in_place_marker_dir(overlapping.primary()).exists());
        let first = f.prepare().await;
        let Outcome::Prepared {
            workspace,
            worktree_incarnation,
            mode: ColocatedWorkspaceMode::Worktree,
        } = first.clone()
        else {
            panic!("expected isolated Git preparation: {first:?}");
        };
        assert!(workspace.is_isolated_for(&f.pending.session_id));
        assert_ne!(workspace.cwd, f.pending.source_path);
        assert_eq!(
            prepare_colocated(&f.pending, &f.roots, &f.configured).await,
            first
        );
        let binding = f.pending.finalize(workspace, worktree_incarnation).unwrap();
        verify_colocated_launch(&binding, &f.roots, None)
            .await
            .unwrap();
        assert!(!f.marker().exists());
        f.assert_source_untouched();
    }

    #[tokio::test]
    async fn colocated_in_place_launch_revalidates_the_live_registry_and_source_inode() {
        let f = Fixture::new();
        let binding = f.finalized().await;
        assert!(
            verify_colocated_launch(&binding, &f.roots, None)
                .await
                .is_err()
        );
        assert!(
            verify_colocated_launch(&binding, &f.roots, Some(&[]))
                .await
                .is_err()
        );
        let mut configured = f.configured.clone();
        configured[0].id = "different".into();
        assert!(
            verify_colocated_launch(&binding, &f.roots, Some(&configured))
                .await
                .is_err()
        );
        configured[0].id = f.pending.workspace_id.clone();
        configured[0].canonical_path = f.temp.path().to_str().unwrap().into();
        assert!(
            verify_colocated_launch(&binding, &f.roots, Some(&configured))
                .await
                .is_err()
        );
        f.verify(&binding).await.unwrap();

        let original = f.source.with_file_name("original");
        std::fs::rename(&f.source, &original).unwrap();
        std::fs::create_dir(&f.source).unwrap();
        assert_ne!(
            original.symlink_metadata().unwrap().ino(),
            f.source.symlink_metadata().unwrap().ino()
        );
        assert_eq!(
            f.prepare().await,
            Outcome::Refused {
                code: Refusal::WorktreeConflict
            }
        );
        assert!(f.verify(&binding).await.is_err());
        std::fs::remove_dir(&f.source).unwrap();
        symlink(&original, &f.source).unwrap();
        assert_eq!(
            f.prepare().await,
            Outcome::Refused {
                code: Refusal::SourceNotCanonical
            }
        );
        assert!(f.verify(&binding).await.is_err());
        std::fs::remove_file(&f.source).unwrap();
        std::fs::rename(original, &f.source).unwrap();
        f.verify(&binding).await.unwrap();

        // Even an unchanged inode/marker cannot admit a workspace that became
        // a Git root (including a broken .git entry) or a Git subdirectory.
        std::fs::create_dir(f.source.join(".git")).unwrap();
        assert!(f.verify(&binding).await.is_err());
        std::fs::remove_dir(f.source.join(".git")).unwrap();
        git_output(f.source.parent().unwrap(), ["init"])
            .await
            .unwrap();
        assert!(f.verify(&binding).await.is_err());
        assert_eq!(
            f.prepare().await,
            Outcome::Refused {
                code: Refusal::IoError
            }
        );
    }

    #[tokio::test]
    async fn colocated_in_place_marker_identity_is_checked_on_every_retry_and_launch() {
        let f = Fixture::new();
        let binding = f.finalized().await;
        let path = f.marker();
        let pristine = std::fs::read(&path).unwrap();
        let mut stale = f.pending.clone();
        stale.preparation_id = "another".into();
        assert_eq!(
            prepare_colocated_with_in_place(&stale, &f.roots, &f.configured, true).await,
            Outcome::Refused {
                code: Refusal::WorktreeConflict
            }
        );
        for (key, value) in [
            ("schema", serde_json::json!(2)),
            ("session_id", serde_json::json!("other")),
            ("preparation_id", serde_json::json!("other")),
            ("workspace_id", serde_json::json!("other")),
            ("source_path", serde_json::json!("/other")),
            ("worktree_incarnation", serde_json::json!("invalid")),
            ("ino", serde_json::json!(0)),
            ("unknown", serde_json::json!(true)),
        ] {
            let mut changed: serde_json::Value = serde_json::from_slice(&pristine).unwrap();
            changed[key] = value;
            std::fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
            assert_eq!(
                f.prepare().await,
                Outcome::Refused {
                    code: Refusal::WorktreeConflict
                },
                "{key}"
            );
            assert!(f.verify(&binding).await.is_err(), "{key}");
        }
        std::fs::write(&path, &pristine).unwrap();
        let mut other_incarnation = binding.clone();
        other_incarnation.worktree_incarnation = "f".repeat(32);
        assert!(f.verify(&other_incarnation).await.is_err());

        // A marker in more than one root is ambiguous, even with equal contents.
        let legacy_dir = in_place_marker_dir(f.roots.all().nth(1).unwrap());
        std::fs::create_dir_all(&legacy_dir).unwrap();
        std::fs::set_permissions(&legacy_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let duplicate = legacy_dir.join(path.file_name().unwrap());
        std::fs::write(&duplicate, &pristine).unwrap();
        assert_eq!(
            f.prepare().await,
            Outcome::Refused {
                code: Refusal::WorktreeConflict
            }
        );
        assert!(f.verify(&binding).await.is_err());
        std::fs::remove_file(&duplicate).unwrap();

        for bytes in [b"{".to_vec(), vec![b' '; 8193]] {
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(
                f.prepare().await,
                Outcome::Refused {
                    code: Refusal::WorktreeConflict
                }
            );
            assert!(f.verify(&binding).await.is_err());
        }
        std::fs::remove_file(&path).unwrap();
        assert!(f.verify(&binding).await.is_err());
        std::fs::write(&duplicate, &pristine).unwrap();
        // A link does not supply another attestation.
        symlink(&duplicate, &path).unwrap();
        assert_eq!(
            f.prepare().await,
            Outcome::Refused {
                code: Refusal::WorktreeConflict
            }
        );
        assert!(f.verify(&binding).await.is_err());
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(&duplicate).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(
            f.prepare().await,
            Outcome::Refused {
                code: Refusal::WorktreeConflict
            }
        );
        assert!(f.verify(&binding).await.is_err());
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, pristine).unwrap();
        f.verify(&binding).await.unwrap();
    }

    #[test]
    fn colocated_in_place_marker_creation_respects_the_serialized_size_bound() {
        let f = Fixture::new();
        std::fs::create_dir(f.roots.primary()).unwrap();
        let mut pending = f.pending.clone();
        // A normalized wire path can still expand when JSON-escaped.
        pending.source_path = format!("/{}", "\\".repeat(4095));
        pending.validate().unwrap();
        assert!(matches!(
            create_in_place_marker(f.roots.primary(), &pending, 1),
            Err(Refusal::WorktreeConflict)
        ));
        assert!(!f.marker().exists());
    }

    #[tokio::test]
    async fn colocated_in_place_marker_cleanup_removes_only_regular_session_markers() {
        let f = Fixture::new();
        let binding = f.finalized().await;
        let path = f.marker();
        let primary_dir = path.parent().unwrap();
        let legacy_dir = in_place_marker_dir(f.roots.all().nth(1).unwrap());
        std::fs::create_dir_all(&legacy_dir).unwrap();
        std::fs::set_permissions(&legacy_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let duplicate = legacy_dir.join(path.file_name().unwrap());
        std::fs::copy(&path, &duplicate).unwrap();
        let other = primary_dir.join("other.json");
        std::fs::write(&other, b"another session").unwrap();
        let outside = primary_dir.parent().unwrap().join("outside.json");
        std::fs::write(&outside, b"preserve").unwrap();
        remove_in_place_marker(&f.roots, "../outside");
        assert!(outside.is_file());
        remove_in_place_marker(&f.roots, &f.pending.session_id);
        assert!(!path.exists());
        assert!(!duplicate.exists());
        assert!(other.is_file());
        assert!(f.verify(&binding).await.is_err());
        f.assert_source_untouched();

        symlink(f.source.join("shared.txt"), &path).unwrap();
        std::fs::create_dir(&duplicate).unwrap();
        remove_in_place_marker(&f.roots, &f.pending.session_id);
        assert!(path.symlink_metadata().unwrap().is_symlink());
        assert!(duplicate.is_dir());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(duplicate).unwrap();
        std::fs::remove_dir(&legacy_dir).unwrap();
        symlink(&f.source, &legacy_dir).unwrap();
        let shared = f.source.join("sess-in-place.json");
        std::fs::write(&shared, b"shared data, not a marker").unwrap();
        // A substituted marker directory never admits a launch, writes a
        // marker in shared data, or allows deletion through the symlink.
        assert_eq!(
            f.prepare().await,
            Outcome::Refused {
                code: Refusal::WorktreeConflict
            }
        );
        remove_in_place_marker(&f.roots, &f.pending.session_id);
        assert_eq!(std::fs::read(shared).unwrap(), b"shared data, not a marker");
        assert_eq!(std::fs::read(f.source.join("shared.txt")).unwrap(), b"keep");
    }
}

#[cfg(test)]
#[tokio::test]
async fn attest_existing_dirty_session_worktree() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir(&source).unwrap();
    git_output(&source, ["init"]).await.unwrap();
    git_output(
        &source,
        [
            "-c",
            "user.name=Cowboy",
            "-c",
            "user.email=test@example.com",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ],
    )
    .await
    .unwrap();
    let roots = WorktreeRoots::single(temp.path().join("worktrees"));
    let configured = [MachineWorkspace {
        id: "repo".into(),
        display_name: "repo".into(),
        canonical_path: source.to_str().unwrap().into(),
    }];
    let pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema":1, "phase":"colocated_pending_v1", "preparation_id":"advance-prep",
        "session_id":"session", "machine_id":"machine", "workspace_id":"repo",
        "source_path":source, "account_id":"86d71674-0063-4bb1-ada9-396e0c55bc7e",
    }))
    .unwrap();
    let missing = roots.primary().join("session");
    assert_eq!(
        attest_existing_colocated(
            pending.clone(),
            missing.to_str().unwrap(),
            &roots,
            &configured,
            false
        )
        .await,
        Err(Refusal::WorktreeConflict),
    );
    assert!(!missing.exists());
    let prepared = prepare(
        PrepareWorkspaceRequest {
            root: pending.source_path.clone(),
            session_id: pending.session_id.clone(),
            base_session_id: None,
            include_uncommitted: None,
            base_worktree: None,
        },
        roots.primary(),
    )
    .await
    .unwrap();
    let checkout = Path::new(&prepared.path);
    std::fs::write(checkout.join("dirty.txt"), b"dirty session content").unwrap();
    let before = git_output(checkout, ["status", "--porcelain"])
        .await
        .unwrap();
    let binding =
        attest_existing_colocated(pending.clone(), &prepared.path, &roots, &configured, false)
            .await
            .unwrap();
    verify_colocated_launch(&binding, &roots, Some(&configured))
        .await
        .unwrap();
    assert_eq!(
        git_output(checkout, ["status", "--porcelain"])
            .await
            .unwrap(),
        before
    );
    assert_eq!(
        std::fs::read(checkout.join("dirty.txt")).unwrap(),
        b"dirty session content"
    );
    let mut retry = pending;
    retry.preparation_id = "replay-after-disconnect".into();
    assert_eq!(
        attest_existing_colocated(retry.clone(), &prepared.path, &roots, &configured, false)
            .await
            .unwrap(),
        binding
    );
    git_output(checkout, ["checkout", "-b", "foreign-branch"])
        .await
        .unwrap();
    assert_eq!(
        attest_existing_colocated(retry, &prepared.path, &roots, &configured, false).await,
        Err(Refusal::WorktreeConflict)
    );
}

#[cfg(test)]
#[tokio::test]
async fn colocated_advance_and_reclaim_support_both_prefixes_and_reject_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let source = root.join("repo");
    git_output(&root, ["init", "-b", "main", "repo"])
        .await
        .unwrap();
    git_output(&source, ["config", "user.name", "Test"])
        .await
        .unwrap();
    git_output(&source, ["config", "user.email", "test@example.invalid"])
        .await
        .unwrap();
    std::fs::write(source.join("file.txt"), "first\n").unwrap();
    git_output(&source, ["add", "file.txt"]).await.unwrap();
    git_output(&source, ["commit", "-m", "first"])
        .await
        .unwrap();
    let first = git_output(&source, ["rev-parse", "HEAD"]).await.unwrap();
    std::fs::write(source.join("file.txt"), "second\n").unwrap();
    git_output(&source, ["add", "file.txt"]).await.unwrap();
    git_output(&source, ["commit", "-m", "second"])
        .await
        .unwrap();
    let second = git_output(&source, ["rev-parse", "HEAD"]).await.unwrap();
    let origin = root.join("origin.git");
    git_output(&root, ["clone", "--bare", "repo", "origin.git"])
        .await
        .unwrap();
    git_output(
        &source,
        ["remote", "add", "origin", origin.to_str().unwrap()],
    )
    .await
    .unwrap();

    let managed = root.join("managed");
    std::fs::create_dir_all(&managed).unwrap();
    let roots = WorktreeRoots::single(managed.clone());
    let configured = vec![MachineWorkspace {
        id: "repo".into(),
        display_name: "repo".into(),
        canonical_path: source.display().to_string(),
    }];

    for (id, branch_name) in [
        (
            "sess-adv-canonical",
            canonical_session_branch("sess-adv-canonical"),
        ),
        ("sess-adv-legacy", legacy_session_branch("sess-adv-legacy")),
    ] {
        let wt = managed.join(id);
        git_output(
            &source,
            [
                "worktree",
                "add",
                "-b",
                &branch_name,
                wt.to_str().unwrap(),
                &second,
            ],
        )
        .await
        .unwrap();
        let pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
            "schema": 1,
            "phase": "colocated_pending_v1",
            "preparation_id": format!("prep-{id}"),
            "session_id": id,
            "machine_id": "machine",
            "workspace_id": "repo",
            "source_path": source,
            "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
        }))
        .unwrap();
        let binding = attest_existing_colocated(
            pending.clone(),
            wt.to_str().unwrap(),
            &roots,
            &configured,
            false,
        )
        .await
        .expect("existing session branch should advance");
        assert_eq!(binding.workspace.cwd, wt.to_str().unwrap());

        // Introducing a conflicting sibling prefix branch blocks advance & reclaim.
        let sibling_branch = if branch_name == canonical_session_branch(id) {
            legacy_session_branch(id)
        } else {
            canonical_session_branch(id)
        };
        git_output(&source, ["branch", &sibling_branch, &first])
            .await
            .unwrap();
        assert_eq!(
            attest_existing_colocated(
                pending.clone(),
                wt.to_str().unwrap(),
                &roots,
                &configured,
                false,
            )
            .await
            .unwrap_err(),
            Refusal::WorktreeConflict
        );
        let cleanup = capture_cleanup_workspace(&managed, id, &wt).unwrap();
        let target = cleanup.observe_source(None).unwrap();
        assert_eq!(cleanup.reclaim_source(&target).await, Some("check_failed"));
        assert!(wt.exists());

        // Removing the conflicting sibling lets the clean published worktree reclaim.
        git_output(&source, ["branch", "-D", &sibling_branch])
            .await
            .unwrap();
        assert_eq!(cleanup.reclaim_source(&target).await, None);
        assert!(!wt.exists());
    }

    // Colocated prepare rejects conflicting dual branches when destination is absent.
    let conflict_id = "sess-colocated-conflict";
    git_output(
        &source,
        ["branch", &canonical_session_branch(conflict_id), &first],
    )
    .await
    .unwrap();
    git_output(
        &source,
        ["branch", &legacy_session_branch(conflict_id), &second],
    )
    .await
    .unwrap();
    let conflict_pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1,
        "phase": "colocated_pending_v1",
        "preparation_id": "prep-conflict",
        "session_id": conflict_id,
        "machine_id": "machine",
        "workspace_id": "repo",
        "source_path": source,
        "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
    }))
    .unwrap();
    assert_eq!(
        prepare_colocated(&conflict_pending, &roots, &configured).await,
        Outcome::Refused {
            code: Refusal::WorktreeConflict
        }
    );
}
