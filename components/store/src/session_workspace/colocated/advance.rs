//! Attest the placement that a dormant session already owns. Unlike ordinary
//! preparation, this path never creates, resets, or copies a Git checkout.

use super::*;

pub async fn attest_existing_colocated(
    mut pending: ColocatedPendingV1,
    expected_cwd: &str,
    roots: &WorktreeRoots,
    configured: &[MachineWorkspace],
    allow_in_place: bool,
) -> std::result::Result<ColocatedBindingV1, Refusal> {
    use Refusal::*;
    pending.validate().map_err(|_| WorktreeConflict)?;
    validate_session_id(&pending.session_id).map_err(|_| WorktreeConflict)?;
    let source = PathBuf::from(&pending.source_path);
    let workspace = configured
        .iter()
        .find(|workspace| workspace.id == pending.workspace_id)
        .ok_or(WorkspaceNotConfigured)?;
    if source.canonicalize().ok().as_ref() != Some(&source)
        || !source.is_dir()
        || Path::new(&workspace.canonical_path)
            .canonicalize()
            .ok()
            .as_ref()
            != Some(&source)
    {
        return Err(WorkspaceNotConfigured);
    }
    let repository = git_maybe(&source, ["rev-parse", "--show-toplevel"])
        .await
        .map_err(|_| IoError)?;
    let Some(repository) = repository else {
        if !allow_in_place || expected_cwd != pending.source_path {
            return Err(WorktreeConflict);
        }
        return attest_existing_in_place(pending, roots, &source).await;
    };
    let repository = PathBuf::from(repository)
        .canonicalize()
        .map_err(|_| IoError)?;
    let relative = source
        .strip_prefix(&repository)
        .map_err(|_| WorktreeConflict)?;
    let root = roots
        .existing_session(&pending.session_id)
        .ok_or(WorktreeConflict)?;
    let _lock = acquire_session_lock(root, &pending.session_id)
        .await
        .map_err(|_| IoError)?;
    let root = root.canonicalize().map_err(|_| IoError)?;
    ensure_no_fork_marker(&root.join(".forks").join(&pending.session_id))?;
    let destination = root.join(&pending.session_id);
    let (gitdir, cwd) = check_checkout(&destination, &repository, relative, &source)
        .await
        .map_err(|_| WorktreeConflict)?;
    refs::ensure_no_conflicting_dual_branch(&repository, &pending.session_id)
        .await
        .map_err(|error| match error {
            refs::DualBranchError::Conflict(_) => WorktreeConflict,
            refs::DualBranchError::Io(_) => IoError,
        })?;
    if cwd.to_str() != Some(expected_cwd)
        || !current_branch(&destination)
            .await
            .map_err(|_| IoError)?
            .as_deref()
            .is_some_and(|branch| is_session_branch_for(branch, &pending.session_id))
    {
        return Err(WorktreeConflict);
    }
    let marker = adopt_worktree_marker(&mut pending, &gitdir)?;
    let workspace = WorkspaceLocation {
        id: pending.workspace_id.clone(),
        worktree_id: pending.session_id.clone(),
        cwd: expected_cwd.to_owned(),
        source_path: pending.source_path.clone(),
    };
    pending
        .finalize(workspace, marker.worktree_incarnation)
        .map_err(|_| WorktreeConflict)
}

fn adopt_worktree_marker(
    pending: &mut ColocatedPendingV1,
    gitdir: &Path,
) -> std::result::Result<Marker, Refusal> {
    use Refusal::*;
    let path = gitdir.join("cowboy-colocated.json");
    if let Some(metadata) = optional_metadata(&path).map_err(|_| IoError)? {
        if !metadata.is_file() || metadata.len() > 8192 {
            return Err(WorktreeConflict);
        }
        let marker: Marker = serde_json::from_slice(&std::fs::read(path).map_err(|_| IoError)?)
            .map_err(|_| WorktreeConflict)?;
        pending.preparation_id.clone_from(&marker.preparation_id);
        pending.base_session_id.clone_from(&marker.base_session_id);
        pending.include_uncommitted = marker.include_uncommitted;
        if !marker.matches(pending) || pending.validate().is_err() {
            return Err(WorktreeConflict);
        }
        File::open(gitdir)
            .and_then(|file| file.sync_all())
            .map_err(|_| IoError)?;
        return Ok(marker);
    }
    // The session's exact branch and private registered checkout have already
    // been verified. Dirty files belong to that session and are not touched.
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

async fn attest_existing_in_place(
    mut pending: ColocatedPendingV1,
    roots: &WorktreeRoots,
    source: &Path,
) -> std::result::Result<ColocatedBindingV1, Refusal> {
    use Refusal::*;
    let root = roots
        .for_source(&pending.session_id, source)
        .map_err(|_| IoError)?;
    let _lock = acquire_session_lock(root, &pending.session_id)
        .await
        .map_err(|_| IoError)?;
    let root = root.canonicalize().map_err(|_| IoError)?;
    ensure_no_fork_marker(&root.join(".forks").join(&pending.session_id))?;
    if let Some((_, marker)) =
        find_in_place_marker(roots, &pending.session_id).map_err(|_| WorktreeConflict)?
    {
        pending.preparation_id.clone_from(&marker.preparation_id);
    }
    pending.validate().map_err(|_| WorktreeConflict)?;
    let Outcome::Prepared {
        workspace,
        worktree_incarnation,
        mode,
    } = prepare_in_place(&pending, roots, &root, source, true)?
    else {
        return Err(WorktreeConflict);
    };
    pending
        .finalize_with_mode(workspace, worktree_incarnation, mode)
        .map_err(|_| WorktreeConflict)
}
