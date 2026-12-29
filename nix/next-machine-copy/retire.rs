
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

pub async fn retire_checkout(root:&Path,id:&str,source:&Path,proof:&str)->Result<String>{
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
    if !present()? {return Ok("absent".into())}
    let tree=capture_cleanup_workspace(root,id,&path)?;
    let target=tree.observe_source(Some(source.into()))?;
    ensure!(checkout_proof(root,id,source).await?==proof,"different checkout");
    let branch=&target.registration.branch_ref;
    let head=revision(&path,branch).await?;
    if let Some(reason)=local_work(&path,source,branch).await? {return Ok(reason)}
    if dirty(&path).await? {return Ok("Files changed during inspection.".into())}
    let common=common_dir(source).await?;
    ensure!(revision(&path,branch).await?==head && checkout_proof(root,id,source).await?==proof,"checkout changed");
    tree.verify_source(&target).await?;
    if dirty(&path).await? {return Ok("Files changed during inspection.".into())}
    tree.verify()?;
    git_output(&common,[OsStr::new("worktree"),OsStr::new("remove"),OsStr::new("--"),path.as_os_str()]).await?;
    ensure!(!present()?,"checkout remains");
    Ok("absent".into())
}
