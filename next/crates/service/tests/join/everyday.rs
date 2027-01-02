// The everyday file beside the ledger, read while the service runs.
use super::*;

pub(super) fn everyday(root: &Path, text: &str) -> Result<()> {
    let dir = root.join("config");
    fs::create_dir_all(&dir)?;
    // As `matrix config apply` does: a new file under the same name.
    let new = dir.join("new");
    fs::write(&new, format!("schema = 1\n{text}"))?;
    Ok(fs::rename(new, dir.join("matrix-service.toml"))?)
}

#[tasks::test]
#[ignore = "staged service"]
async fn the_idle_time_changes_while_running_and_a_bad_edit_changes_nothing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = Rig::new(root.path(), tasks(), |_| {}).await?;
    r.person(create("n-1")).await?;
    r.until("no start", |r| r.texts("n-1") == ["keep"]).await?;
    r.finish("n-1", "EndTurn").await?;
    r.pump(1500).await?;
    ensure!(r.slept.is_empty(), "{:?}", r.slept);
    everyday(root.path(), "[sessions]\nhibernate_after = 1\n")?;
    r.pump(6500).await?;
    ensure!(r.slept.is_empty(), "{:?}", r.slept);
    everyday(root.path(), "[sessions]\nhibernate_after = \"1s\"\n")?;
    r.pump(8000).await?;
    ensure!(r.slept == ["n-1"], "{:?}", r.slept);
    // The service does not start with a file that it cannot use.
    r.host.child.kill().await?;
    everyday(root.path(), "[calls]\nmax_active_per_parent = 4\n")?;
    ensure!(Process::start(&r.cfg).await.is_err());
    Ok(())
}

#[tasks::test]
#[ignore = "staged service"]
async fn account_limits_change_while_running_and_never_above_the_reviewed_one() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = Rig::new(root.path(), tasks(), |v| {
        let limits = &mut v["account"]["policy"]["limits"];
        limits["sessions_at_once"] = json!(2);
        limits["turns_at_once"] = json!(2);
    })
    .await?;
    everyday(root.path(), "[accounts]\nmax_sessions_per_account = 1\n")?;
    r.pump(6500).await?;
    r.person(create("n-1")).await?;
    r.until("no start", |r| r.texts("n-1") == ["keep"]).await?;
    r.person(create("n-2")).await?;
    r.pump(1500).await?;
    ensure!(r.texts("n-2").is_empty());
    everyday(root.path(), "[accounts]\nmax_sessions_per_account = 9\n")?;
    r.until("the place stayed closed", |r| r.texts("n-2") == ["keep"])
        .await?;
    r.person(create("n-3")).await?;
    r.pump(1500).await?;
    ensure!(r.texts("n-3").is_empty() && r.slept.is_empty());
    r.host.stop().await
}
