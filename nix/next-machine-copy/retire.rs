
// Included only in the separate Machine package. RootIdentity includes birth
// time, so recreating a checkout at the same location does not confer ownership.
pub async fn checkout_proof(root: &Path, id: &str, source: &Path) -> Result<String> {
    let tree = capture_cleanup_workspace(root,id,&root.join(id))?;
    let target = tree.observe_source(Some(source.into()))?;
    tree.verify_source(&target).await?;
    let registration = &target.registration;
    Ok(serde_json::to_string(&(tree.root_identity()?, &registration.git_dir, &registration.branch_ref))?)
}

async fn local_work(path: &Path, source: &Path, branch: &str) -> Result<Option<String>> {
    let head = revision(path,branch).await?;
    let stable = git_output(source,["rev-parse","--verify","HEAD^{commit}"]).await?;
    ensure!(git_output(source,["symbolic-ref","HEAD"]).await? != branch, "source uses session branch");
    let changes = git_command(path,["-c","core.fsmonitor=false","status","--porcelain=v1","--no-renames","-z","--untracked-files=all","--ignored=traditional","--ignore-submodules=none"]).await?;
    ensure!(changes.status.success(),"cannot inspect work");
    let mut files = Vec::new();
    let mut count=0;
    for row in changes.stdout.split(|b|*b==0).filter(|r|!r.is_empty()) {
        ensure!(row.len()>3,"unknown status");
        count+=1;
        if files.len()<5 {
            files.push(String::from_utf8_lossy(&row[3..]).chars().map(|c| if c.is_control() {'?'} else {c}).take(100).collect::<String>());
        }
    }
    let range=format!("{stable}..{head}");
    let commits=git_output(path,["rev-list","--count",&range]).await?.parse::<usize>()?;
    let mut reasons=Vec::new();
    if count>0 {reasons.push(format!("{count} changed, untracked or ignored paths: {}",files.join(", ")));}
    if commits>0 {
        let tips=git_output(path,["rev-list","--max-count=5",&range]).await?;
        reasons.push(format!("{commits} commits outside the project HEAD: {}",tips.lines().map(|s|s.chars().take(12).collect::<String>()).collect::<Vec<_>>().join(", ")));
    }
    Ok((!reasons.is_empty()).then(||reasons.join(". ")))
}

// These are local to the linked worktree. Unlike a shared branch or stash,
// Git can remove them along with a clean tree.
async fn private_work(path: &Path, git_dir: &Path) -> Result<Option<String>> {
    if git_dir.join("config.worktree").symlink_metadata().map(|_| true).or_else(missing)? {
        return Ok(Some("This checkout has its own config.worktree.".into()));
    }
    let reference = git_output(path,["for-each-ref","--count=1","--format=%(refname)","refs/worktree/"]).await?;
    if !reference.is_empty() {
        return Ok(Some(format!("Private Git reference: {}", reference.chars().take(160).collect::<String>())));
    }
    let index = git_command(path,["ls-files","--stage","-z"]).await?;
    ensure!(index.status.success(),"cannot inspect submodules");
    for entry in index.stdout.split(|b| *b==0).filter(|e|e.starts_with(b"160000 ")) {
        use std::os::unix::ffi::OsStrExt;
        let name = entry.splitn(2,|b|*b==b'\t').nth(1).context("invalid gitlink")?;
        if path.join(OsStr::from_bytes(name)).join(".git").symlink_metadata().map(|_|true).or_else(missing)? {
            let label = String::from_utf8_lossy(name).chars().map(|c| if c.is_control() {'?'} else {c}).take(120).collect::<String>();
            return Ok(Some(format!("Initialized submodule: {label}. Git keeps this checkout.")));
        }
    }
    Ok(None)
}

fn missing(error: std::io::Error) -> std::io::Result<bool> {
    if error.kind()==std::io::ErrorKind::NotFound {Ok(false)} else {Err(error)}
}

// Extra veto for visible, unrelated Linux processes. No authority to stop
// them. This snapshot supplements, and cannot replace, the worker gates.
fn visible_use(path: &Path) -> Result<bool> {
    let here = |link: PathBuf| std::fs::read_link(link).is_ok_and(|p| p.starts_with(path));
    for entry in std::fs::read_dir("/proc")?.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {continue};
        if pid == std::process::id() {continue}
        if here(entry.path().join("cwd")) {return Ok(true)}
        if let Ok(files) = std::fs::read_dir(entry.path().join("fd"))
            && files.flatten().any(|f|here(f.path())) {return Ok(true)}
    }
    Ok(false)
}

// A managed child begins with the uncommitted files of its caller. They are a
// copy and no work of the child. This is its tree as it was made, before any
// worker. A tree that is still the same holds nothing of its own.
async fn contents(path: &Path, branch: &str) -> Result<String> {
    use sha2::{Digest as _, Sha256};
    use std::os::unix::{ffi::OsStrExt as _, fs::PermissionsExt as _};
    const MOST: u64 = 1 << 30;
    let head = revision(path, branch).await?;
    // It refuses an index that can hide changes.
    dirty(path).await?;
    let index = git_command(path, ["ls-files", "--stage", "-z"]).await?;
    let status = git_command(path, ["-c", "core.fsmonitor=false", "status", "--porcelain=v1", "--no-renames", "-z", "--untracked-files=all", "--ignored=traditional", "--ignore-submodules=none"]).await?;
    ensure!(index.status.success() && status.status.success(), "cannot inspect work");
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut hash = Sha256::new();
        for part in [head.as_bytes(), &index.stdout, &status.stdout] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        let mut left = MOST;
        for row in status.stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            ensure!(row.len() > 3, "unknown status");
            let file = path.join(OsStr::from_bytes(&row[3..]));
            let meta = match file.symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    hash.update([0]);
                    continue;
                }
                meta => meta?,
            };
            if meta.is_symlink() {
                hash.update([1]);
                hash.update(Sha256::digest(std::fs::read_link(&file)?.as_os_str().as_bytes()));
            } else {
                // Git names a whole directory only if it is ignored or a repository of its own.
                ensure!(meta.is_file() && meta.len() <= left, "cannot compare work");
                left -= meta.len();
                let mut one = Sha256::new();
                std::io::copy(&mut File::open(&file)?, &mut one)?;
                hash.update([2]);
                hash.update(meta.permissions().mode().to_le_bytes());
                hash.update(one.finalize());
            }
        }
        Ok(format!("{:x}", hash.finalize()))
    }).await?
}

fn copied(root: &Path, id: &str) -> PathBuf {
    root.join(".locks").join(format!(".copied-{id}"))
}

async fn untouched(root: &Path, id: &str, path: &Path, branch: &str) -> bool {
    let Ok(made) = std::fs::read(copied(root, id)) else {return false};
    contents(path, branch).await.is_ok_and(|now| now.as_bytes() == made)
}

pub async fn retire_checkout(root:&Path,id:&str,source:&Path,proof:&str)->Result<(String,bool)>{
    ensure!(id.starts_with("n-") && id.len()>2,"not a new session");
    validate_session_id(id)?;
    ensure!(root.canonicalize()?==root && source.canonicalize()?==source,"linked path");
    let path=root.join(id);
    ensure!(!path.starts_with(source) && !source.starts_with(&path),"source overlaps");
    let _lock=acquire_session_lock(root,id).await?;
    let present=|| -> Result<bool> {match path.symlink_metadata(){
        Ok(meta)=>{ensure!(meta.is_dir(),"not a directory");Ok(true)}
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(false),
        Err(e)=>Err(e.into()),
    }};
    if !present()? {return Ok(("absent".into(),false))}
    let tree=capture_cleanup_workspace(root,id,&path)?;
    let target=tree.observe_source(Some(source.into()))?;
    ensure!(checkout_proof(root,id,source).await?==proof,"different checkout");
    let branch=&target.registration.branch_ref;
    let head=revision(&path,branch).await?;
    let own=!untouched(root,id,&path,branch).await;
    if own {
        if let Some(reason)=local_work(&path,source,branch).await? {return Ok((reason,true))}
        if dirty(&path).await? {return Ok(("Files changed during inspection.".into(),false))}
    }
    let common=common_dir(source).await?;
    ensure!(revision(&path,branch).await?==head && checkout_proof(root,id,source).await?==proof,"checkout changed");
    if let Some(reason)=private_work(&path,&target.registration.git_dir).await? {return Ok((reason,true))}
    let check=path.clone();
    if tokio::task::spawn_blocking(move || visible_use(&check)).await?? {
        return Ok(("Another process is using this checkout. Waiting to check again.".into(),false));
    }
    tree.verify_source(&target).await?;
    let changed=if own {dirty(&path).await?} else {!untouched(root,id,&path,branch).await};
    if changed {return Ok(("Files changed during inspection.".into(),false))}
    tree.verify()?;
    let mut remove=vec![OsStr::new("worktree"),OsStr::new("remove")];
    if !own {remove.push(OsStr::new("--force"));}
    remove.extend([OsStr::new("--"),path.as_os_str()]);
    git_output(&common,remove).await?;
    ensure!(!present()?,"checkout remains");
    let _=std::fs::remove_file(copied(root,id));
    Ok(("absent".into(),false))
}
// Called only by the session workspace adapter, never by a worker. The
// per-name lock covers Git, fork copying and the completion record together.
pub async fn prepare_checkout(
    request: PrepareWorkspaceRequest,
    root: &Path,
    operation: Option<&str>,
) -> Result<serde_json::Value> {
    let _lock = lock_request(&request, root).await?;
    let id = request.session_id.clone();
    let base = request.base_session_id.clone();
    let copy = request.include_uncommitted;
    let prepared = prepare_locked(request, root, false).await?;
    let mut result = serde_json::to_value(&prepared)?;
    if !id.starts_with("n-") || !prepared.isolated {
        return Ok(result);
    }
    let Ok(proof) = checkout_proof(root, &id, Path::new(&prepared.source_path)).await else {
        return Ok(result);
    };
    if prepared.created {
        result["checkout_proof"] = serde_json::json!(proof);
        // Without this record the tree counts as work of its own and stays.
        let tree = Path::new(&prepared.path);
        if id.starts_with("n-c-")
            && base.is_some()
            && copy != Some(false)
            && let Ok(branch) = git_output(tree, ["symbolic-ref", "HEAD"]).await
            && let Ok(made) = contents(tree, &branch).await
            && let Ok(mut file) = File::create_new(copied(root, &id))
        {
            use std::io::Write as _;
            let _ = file.write_all(made.as_bytes()).and_then(|()| file.sync_all());
        }
    }
    let Some(op) = operation.filter(|op| {
        op.strip_prefix("worktree-")
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    }) else {
        return Ok(result);
    };
    // A different operation, changed registration, replaced directory or
    // different HEAD cannot inherit a receipt. A partial record is no proof.
    let receipt = serde_json::to_vec(&(
        op,
        id,
        base,
        copy,
        prepared.source_path,
        prepared.path,
        prepared.revision,
        &proof,
    ))?;
    let path = root.join(".locks").join(format!(".complete-{op}"));
    if prepared.created {
        // Failure leaves exactly the old behaviour on lost reply. Never
        // overwrite an earlier record, even after the directory vanished.
        use std::io::Write as _;
        if let Ok(mut file) = File::create_new(&path) {
            let _ = file.write_all(&receipt).and_then(|()| file.sync_all());
        }
    } else if path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() == receipt.len() as u64)
        && std::fs::read(&path).is_ok_and(|r| r == receipt)
    {
        result["checkout_proof"] = serde_json::json!(proof);
        result["completed_operation"] = serde_json::json!(op);
    }
    Ok(result)
}

#[cfg(test)]
#[tokio::test]
async fn checkout_completion_receipt() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let source = tmp.path().join("repo");
    let root = tmp.path().join("trees");
    std::fs::create_dir(&source)?;
    std::fs::create_dir(&root)?;
    git_output(&source, ["init", "-q"]).await?;
    git_output(
        &source,
        [
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "one",
        ],
    )
    .await?;
    let op = "worktree-0123456789abcdef0123456789abcdef";
    let request = || PrepareWorkspaceRequest {
        root: source.display().to_string(),
        session_id: "n-abc".into(),
        ..Default::default()
    };
    let first = prepare_checkout(request(), &root, Some(op)).await?;
    assert_eq!(first["created"], true);
    let replay = prepare_checkout(request(), &root, Some(op)).await?;
    assert_eq!(replay["created"], false);
    assert_eq!(replay["completed_operation"], op, "{replay}");
    assert_eq!(replay["checkout_proof"], first["checkout_proof"]);
    let other = "worktree-1123456789abcdef0123456789abcdef";
    for wrong in [None, Some(other)] {
        let held = prepare_checkout(request(), &root, wrong).await?;
        assert!(held["completed_operation"].is_null() && held["checkout_proof"].is_null());
    }
    let dir = root.join("n-abc");
    let old = root.join("saved");
    std::fs::rename(&dir, &old)?;
    std::fs::create_dir(&dir)?;
    std::fs::copy(old.join(".git"), dir.join(".git"))?;
    std::fs::write(dir.join("mine"), b"foreign")?;
    let held = prepare_checkout(request(), &root, Some(op)).await?;
    assert!(held["completed_operation"].is_null() && held["checkout_proof"].is_null());
    assert_eq!(std::fs::read(dir.join("mine"))?, b"foreign");
    std::fs::rename(&dir, root.join("foreign"))?;
    std::fs::rename(&old, &dir)?;
    std::fs::write(
        root.join(".locks").join(format!(".complete-{op}")),
        b"partial",
    )?;
    assert!(prepare_checkout(request(), &root, Some(op)).await?["completed_operation"].is_null());
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn a_copy_goes_unless_its_child_changed_it() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let source = tmp.path().canonicalize()?.join("repo");
    let root = tmp.path().canonicalize()?.join("trees");
    std::fs::create_dir(&source)?;
    std::fs::create_dir(&root)?;
    git_output(&source, ["init", "-q"]).await?;
    git_output(&source, ["config", "user.name", "test"]).await?;
    git_output(&source, ["config", "user.email", "test@example.invalid"]).await?;
    std::fs::write(source.join("file"), "one")?;
    git_output(&source, ["add", "."]).await?;
    git_output(&source, ["commit", "-qm", "one"]).await?;
    let request = |id: &str, base: Option<&str>| PrepareWorkspaceRequest {
        root: source.display().to_string(),
        session_id: id.into(),
        base_session_id: base.map(str::to_owned),
        base_worktree: base.map(|base| root.join(base)),
        ..Default::default()
    };
    prepare_checkout(request("n-caller", None), &root, None).await?;
    let caller = root.join("n-caller");
    std::fs::write(caller.join("file"), "two")?;
    std::fs::write(caller.join("new"), "new")?;
    for (id, goes) in [("n-c-a", true), ("n-c-b", false), ("n-c-c", false), ("n-fork", false)] {
        let made = prepare_checkout(request(id, Some("n-caller")), &root, None).await?;
        let proof = made["checkout_proof"].as_str().context("no proof")?;
        let tree = root.join(id);
        assert_eq!(std::fs::read(tree.join("new"))?, b"new");
        // The same size and the same status, but other words.
        match id {
            "n-c-b" => std::fs::write(tree.join("new"), "own")?,
            "n-c-c" => std::fs::write(tree.join("more"), "own")?,
            _ => {}
        }
        let (said, kept) = retire_checkout(&root, id, &source, proof).await?;
        assert_eq!((said == "absent", kept, tree.exists()), (goes, !goes, !goes), "{id}: {said}");
    }
    assert_eq!(std::fs::read(caller.join("new"))?, b"new");
    Ok(())
}
