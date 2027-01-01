// No path from a retirement request is a deletion target. Resolve the session
// name against the current Machine configuration and compare the original proof.
use super::*;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Retirement {
    retire: String,
    project: String,
    checkout: String,
    proof: String,
}

pub(super) async fn run(value: serde_json::Value, workspaces: &[MachineWorkspace],
    roots: &crate::session_workspace::WorktreeRoots, manager:&execution::Manager,
    state:&crate::machine_broker::DurableStateView) -> anyhow::Result<serde_json::Value> {
    let q:Retirement=serde_json::from_value(value)?;
    let id=&q.retire;
    anyhow::ensure!(id.starts_with("n-") && id.len()>2 && !q.proof.is_empty(),"missing identity");
    validate_session_workspace_root(&q.project,workspaces)?;
    let source=Path::new(&q.project);
    let root=roots.for_source(id,source)?;
    let path=root.join(id);
    anyhow::ensure!(path==Path::new(&q.checkout) && roots.all().all(|other| other==root ||
        matches!(other.join(id).symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound)),
        "ambiguous location");
    anyhow::ensure!(!workspaces.iter().any(|item|Path::new(&item.canonical_path).canonicalize()
        .is_ok_and(|registered|registered.starts_with(&path))),"registered project");
    let _guard=manager.checkout_idle(id).await?;
    let (outcome,retained)=state.retire_checkout(id,root,source,&q.proof).await?;
    Ok(serde_json::json!({"retire":id,"outcome":outcome,"retained":retained}))
}
