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

#[tokio::test]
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

#[tokio::test]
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

#[tokio::test]
#[ignore = "staged service"]
async fn a_full_machine_holds_the_start_and_a_minimum_idle_time_keeps_its_places() -> Result<()> {
    let root = tempfile::tempdir()?;
    capacity(root.path(), 1, false)?;
    everyday(root.path(), "[sessions]\nreclaim_on_capacity = true\n")?;
    let mut r = Rig::new(root.path(), tasks(), |v| {
        v["account"]["policy"]["limits"]["sessions_at_once"] = json!(3);
    })
    .await?;
    r.person(create("n-1")).await?;
    r.until("no start", |r| r.texts("n-1") == ["keep"]).await?;
    // It is accepted, and waits for the Machine, not for its account.
    r.person(create("n-2")).await?;
    r.pump(1500).await?;
    let start = r.hist("n-2").await?["summary"]["start"].clone();
    ensure!(
        start["reason"] == "Waiting for a free start place. Occupied by n-1",
        "{start}"
    );
    r.finish("n-1", "EndTurn").await?;
    r.pump(3000).await?;
    ensure!(r.slept.is_empty() && r.texts("n-2").is_empty());
    // Without the minimum the place is given at once, as before.
    everyday(root.path(), "[sessions]\nreclaim_on_capacity = false\n")?;
    r.until("the place was kept", |r| r.texts("n-2") == ["keep"])
        .await?;
    ensure!(r.slept == ["n-1"], "{:?}", r.slept);

    // Draining, the worker goes on and nothing else begins or gives way.
    r.finish("n-2", "EndTurn").await?;
    r.pump(300).await?;
    capacity(root.path(), 9, true)?;
    let alive = vec![r.worker("n-2")?];
    r.ws = workers::inventory_of(&r.host, &r.line.0, &r.line.1, alive).await?;
    r.person(json!({"tag":"prompt","session":"n-2","operation":"on","text":"on"}))
        .await?;
    r.person(json!({"tag":"prompt","session":"n-1","operation":"on","text":"on"}))
        .await?;
    r.until("the worker stopped", |r| r.texts("n-2") == ["keep", "on"])
        .await?;
    r.finish("n-2", "EndTurn").await?;
    r.pump(2500).await?;
    let start = r.hist("n-1").await?["summary"]["start"].clone();
    ensure!(start["reason"] == "Machine is draining", "{start}");
    ensure!(r.slept == ["n-1"] && r.texts("n-1") == ["keep"]);
    capacity(root.path(), 9, false)?;
    let alive = vec![r.worker("n-2")?];
    r.ws = workers::inventory_of(&r.host, &r.line.0, &r.line.1, alive).await?;
    r.until("a message was lost", |r| r.texts("n-1") == ["keep", "on"])
        .await?;
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn low_memory_ends_no_session_that_was_just_woken() -> Result<()> {
    let root = tempfile::tempdir()?;
    everyday(root.path(), "[sessions]\nmemory_reclaim = true\n")?;
    let mut r = Rig::new(root.path(), tasks(), |_| {}).await?;
    r.person(create("n-1")).await?;
    r.until("no start", |r| r.texts("n-1") == ["keep"]).await?;
    r.finish("n-1", "EndTurn").await?;
    let resources = json!({"memory_total_bytes":1,"memory_available_bytes":1,"swap_total_bytes":0,
        "swap_free_bytes":0,"load_1m_milli":0,"cpu_count":1,"disk_total_bytes":1,
        "disk_available_bytes":1,"memory_headroom_bytes":1,"uptime_seconds":1});
    let mut report = json!({"type":"event","event":{"event":"host_resources","observed_at_ms":1,"resources":resources}});
    r.ws.send(Message::Text(report.to_string().into())).await?;
    r.pump(3000).await?;
    ensure!(r.slept.is_empty(), "{:?}", r.slept);
    // Twenty minutes later, seen from the ledger after a restart.
    r.host.child.kill().await?;
    let db = rusqlite::Connection::open(root.path().join("ledger/ledger.sqlite"))?;
    db.execute("UPDATE service_activity SET changed=changed-1200000", [])?;
    drop(db);
    r.host = Process::start(&r.cfg).await?;
    let alive = vec![r.worker("n-1")?];
    r.ws = workers::inventory_of(&r.host, &r.line.0, &r.line.1, alive).await?;
    r.pump(2500).await?;
    ensure!(r.slept.is_empty(), "nothing is short: {:?}", r.slept);
    report["event"]["resources"]["uptime_seconds"] = json!(2);
    r.ws.send(Message::Text(report.to_string().into())).await?;
    r.pump(2500).await?;
    ensure!(r.slept == ["n-1"], "{:?}", r.slept);
    r.host.stop().await
}

#[tokio::test]
#[ignore = "staged service"]
async fn no_start_without_memory_until_a_report_shows_enough() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut r = Rig::new(root.path(), tasks(), |_| {}).await?;
    let report = |headroom: u64| {
        let resources = json!({"memory_total_bytes":1u64<<40,"memory_available_bytes":1u64<<39,"swap_total_bytes":0,
            "swap_free_bytes":0,"load_1m_milli":0,"cpu_count":1,"disk_total_bytes":1,
            "disk_available_bytes":1,"memory_headroom_bytes":headroom,"uptime_seconds":1});
        let event = json!({"event":"host_resources","observed_at_ms":1,"resources":resources});
        Message::Text(json!({"type":"event","event":event}).to_string().into())
    };
    r.ws.send(report((1 << 30) - 1)).await?;
    r.pump(500).await?;
    r.person(create("n-1")).await?;
    r.pump(2500).await?;
    let start = r.hist("n-1").await?["summary"]["start"].clone();
    ensure!(
        start["reason"] == "waiting for memory; idle sessions can release resources",
        "{start}"
    );
    ensure!(r.texts("n-1").is_empty());
    r.ws.send(report(1 << 30)).await?;
    r.until("no start", |r| r.texts("n-1") == ["keep"]).await?;
    r.host.stop().await
}
