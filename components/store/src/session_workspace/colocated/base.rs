use super::*;

pub(super) async fn default_revision(
    repository: &Path,
    base_ref: &str,
) -> Result<(String, Option<String>, bool)> {
    if git_output(repository, ["remote"]).await?.is_empty() {
        let revision = git_output(repository, ["rev-parse", "--verify", "HEAD^{commit}"])
            .await
            .context("local workspace needs an initial commit before it can be isolated")?;
        return Ok((revision, None, false));
    }
    let (revision, head_ref) = fetch_default_branch(repository, base_ref).await?;
    Ok((revision, Some(head_ref), true))
}

async fn fetch_default_branch(repository: &Path, base_ref: &str) -> Result<(String, String)> {
    require_origin(repository).await?;
    let remote_head = git_remote_output(repository, ["ls-remote", "--symref", "origin", "HEAD"])
        .await
        .context("resolving origin default branch")?;
    let head_ref = parse_remote_head(&remote_head)?;
    let remote_branch = head_ref
        .strip_prefix("refs/heads/")
        .context("origin HEAD is not a branch")?;
    git_output(repository, ["check-ref-format", "--branch", remote_branch])
        .await
        .context("validating origin default branch")?;
    let refspec = format!("+{head_ref}:{base_ref}");
    // A plain fetch also refreshes `refs/remotes/origin/*`, which Review
    // compares against. When another fetch holds that ref (two sessions
    // prepared at once from one checkout, or the user's own fetch), it
    // fails with "cannot lock ref"; the competing fetch refreshes the
    // tracking ref anyway, so retry writing only this session's base.
    let fetched = git_remote_output(
        repository,
        [
            "fetch",
            "--no-recurse-submodules",
            "origin",
            refspec.as_str(),
        ],
    )
    .await;
    match fetched {
        Err(error) if format!("{error:#}").contains("cannot lock ref") => {
            tracing::warn!(
                repository = %repository.display(),
                error = %format!("{error:#}"),
                "remote-tracking ref busy; fetching only the session base"
            );
            git_remote_output(
                repository,
                [
                    "fetch",
                    "--no-recurse-submodules",
                    "--no-write-fetch-head",
                    "--refmap=",
                    "origin",
                    refspec.as_str(),
                ],
            )
            .await
            .map(|_| ())
        }
        other => other.map(|_| ()),
    }
    .context("fetching origin default branch for isolated session")?;
    let revision_spec = format!("{base_ref}^{{commit}}");
    let revision = git_output(repository, ["rev-parse", revision_spec.as_str()])
        .await
        .context("resolving fetched session base")?;
    Ok((revision, head_ref))
}

async fn require_origin(repository: &Path) -> Result<()> {
    // Without a named remote Git can interpret "origin" as a relative path.
    git_output(repository, ["remote", "get-url", "origin"])
        .await
        .context("session workspace requires a configured origin remote")?;
    Ok(())
}

/// Create a new isolated session from a committed snapshot, without copying
/// dirty parent state. Local staging refs take precedence over origin. Use a
/// full object ID to pin a revision independently of a moving staging ref.
/// Existing sessions must resume through the ordinary preparation path.
pub async fn prepare_from_base(
    source: &Path,
    session_id: &str,
    worktree_root: &Path,
    base: &str,
) -> Result<PreparedWorkspace> {
    validate_session_id(session_id)?;
    let source = source
        .canonicalize()
        .context("canonicalizing session source")?;
    let repository = PathBuf::from(git_output(&source, ["rev-parse", "--show-toplevel"]).await?)
        .canonicalize()?;
    let relative = source.strip_prefix(&repository)?.to_owned();
    let _lock = acquire_session_lock(worktree_root, session_id).await?;
    let root = worktree_root.canonicalize()?;
    let destination = root.join(session_id);
    let marker = root.join(".forks").join(session_id);
    let branch = canonical_session_branch(session_id);
    let branch_ref = canonical_session_branch_ref(session_id);
    if destination.starts_with(&repository) || repository.starts_with(&destination) {
        bail!("session destination overlaps source repository");
    }
    if optional_metadata(&destination)?.is_some()
        || optional_metadata(&marker)?.is_some()
        || refs::any_session_branch_exists(&repository, session_id).await?
    {
        bail!("explicit base requires a new session");
    }
    let revision = resolve_base(&repository, base).await?;
    create_worktree_from_branch(
        PrepareWorkspaceRequest {
            root: source.display().to_string(),
            session_id: session_id.to_owned(),
            ..Default::default()
        },
        &root,
        marker,
        source,
        repository,
        relative,
        destination,
        branch,
        branch_ref,
        false,
        Some(revision),
    )
    .await
}

async fn staging_oid(repository: &Path, reference: &str) -> Result<String> {
    let id = reference
        .strip_prefix("refs/staging/")
        .context("invalid staging ref")?;
    if id.contains('/') || id.contains('\0') {
        bail!("invalid staging ref");
    }
    git_output(repository, ["check-ref-format", reference])
        .await
        .context("invalid staging ref")?;
    if git_ref_exists(repository, reference).await? {
        return git_output(repository, ["show-ref", "--verify", "--hash", reference]).await;
    }
    require_origin(repository)
        .await
        .context("requested staging ref is missing locally and origin unavailable")?;
    let advertised =
        git_remote_output(repository, ["ls-remote", "--refs", "origin", reference]).await?;
    advertised
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .find_map(|(oid, name)| (name == reference).then(|| oid.to_owned()))
        .context("requested staging ref is missing")
}

async fn resolve_base(repository: &Path, base: &str) -> Result<String> {
    let oid = if base.starts_with("refs/staging/") {
        staging_oid(repository, base).await?
    } else {
        base.to_owned()
    };
    let format = git_output(repository, ["rev-parse", "--show-object-format"]).await?;
    let width = match format.as_str() {
        "sha1" => 40,
        "sha256" => 64,
        _ => bail!("unsupported Git object format"),
    };
    if oid.len() != width || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("expected refs/staging/<id> or a full Git commit ID");
    }
    let oid = oid.to_ascii_lowercase();
    // Fetch the exact advertised object so a concurrent staging update cannot
    // substitute another revision. Leave tracking refs and FETCH_HEAD alone.
    let kind = ["--no-lazy-fetch", "cat-file", "-t", &oid];
    let object_type = match git_output(repository, kind).await {
        Ok(kind) => kind,
        Err(_) => {
            require_origin(repository)
                .await
                .context("base object missing locally and origin unavailable")?;
            git_remote_output(
                repository,
                [
                    "fetch",
                    "--no-recurse-submodules",
                    "--no-tags",
                    "--no-write-fetch-head",
                    "--refmap=",
                    "origin",
                    &oid,
                ],
            )
            .await
            .context("requested base object is missing or unavailable from origin")?;
            git_output(repository, kind)
                .await
                .context("requested base object is missing")?
        }
    };
    if object_type != "commit" {
        bail!("requested base object is not a commit");
    }
    Ok(oid)
}

#[cfg(test)]
mod tests;
