//! The three switches of a Machine, as a person sets them.
use super::*;
use idle_recovery::*;
use trash::again;

const MINUTE: u64 = 60_000;

async fn ask(l: &Lab, body: Value) -> Result<(u16, String)> {
    let person = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    l.host
        .request("/v1/maintenance", Some(&body.to_string()), &person)
        .await
}

async fn set(l: &Lab, change: Value) -> Result<Value> {
    let (code, text) = ask(l, change).await?;
    ensure!(code == 200, "{code} {text}");
    Ok(serde_json::from_str::<Value>(&text)?["machines"][0].clone())
}

fn quiet_for(l: &Lab, minutes: u64) -> Result<()> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let at = u64::try_from(now.as_millis())? - minutes * MINUTE;
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    let set = "UPDATE service_activity SET changed=? WHERE session='n-a'";
    ensure!(db.execute(set, [at])? == 1);
    Ok(())
}

async fn configured(l: &mut Lab, names: &[&str], seq: u64) -> Result<()> {
    with(l, &json!(names.iter().map(|n| (*n, true)).collect::<BTreeMap<_, _>>()), seq).await
}

async fn with(l: &mut Lab, values: &Value, seq: u64) -> Result<()> {
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    for (name, value) in values.as_object().context("settings")? {
        cfg[name] = value.clone();
    }
    fs::write(&l.cfg, cfg.to_string())?;
    let alive = vec![worker(&l.start, seq)];
    again(l, true, alive).await
}

async fn memory(l: &mut Lab, mib: u64) -> Result<()> {
    let seen = json!({"type":"event","event":{"event":"host_resources","observed_at_ms":1,"resources":{
        "memory_total_bytes":1_u64<<36,"memory_available_bytes":1_u64<<35,"memory_headroom_bytes":mib<<20,
        "swap_total_bytes":0,"swap_free_bytes":0,"load_1m_milli":0,"cpu_count":1,
        "disk_total_bytes":1,"disk_available_bytes":1,"uptime_seconds":1}}});
    Ok(l.ws.send(Message::Text(seen.to_string().into())).await?)
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn an_idle_session_sleeps_while_its_machine_is_short_of_memory() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    assert_eq!(ask(&l, json!({})).await?.0, 404, "not offered");
    configured(&mut l, &["maintenance"], 4).await?;
    let first = set(&l, json!({})).await?;
    let machine = first["machine"].clone();
    assert_eq!(
        first,
        json!({"machine":machine,"memory_reclaim":false,"reclaim_on_capacity":true,"auto_update":false})
    );
    quiet_for(&l, 16)?;
    memory(&mut l, 512).await?;
    ensure!(frames(&mut l.ws, 2500).await?.is_empty(), "switched off");
    let on = set(&l, json!({"machine":machine,"memory_reclaim":true})).await?;
    assert_eq!(on["memory_reclaim"], true);
    assert_eq!(on["reclaim_on_capacity"], true, "the others stay");
    // Not before the choice holds after a restart, too.
    let alive = vec![worker(&l.start, 4)];
    again(&mut l, true, alive).await?;
    assert_eq!(set(&l, json!({})).await?, on);
    memory(&mut l, 1100).await?;
    ensure!(frames(&mut l.ws, 2500).await?.is_empty(), "enough memory");
    quiet_for(&l, 14)?;
    memory(&mut l, 512).await?;
    ensure!(frames(&mut l.ws, 2500).await?.is_empty(), "just used");
    quiet_for(&l, 16)?;
    let sleep = workers::next(&mut l.ws, "hibernate_session").await?;
    assert_eq!(sleep["session_id"], "n-a");
    for (change, code) in [
        (json!({"machine":"gone","memory_reclaim":true}), 404),
        (json!({"machine":machine,"auto_update":true}), 409),
        (json!({"machine":machine,"other":true}), 422),
    ] {
        let (status, text) = ask(&l, change).await?;
        assert_eq!(status, code, "{text}");
    }
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    let agent = format!("Authorization: Bearer {token}\r\n");
    let (status, _) = l
        .host
        .request("/v1/maintenance", Some("{}"), &agent)
        .await?;
    assert!(matches!(status, 401 | 403), "{status}");
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn an_idle_session_keeps_its_place_while_that_is_switched_off() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    configured(&mut l, &["maintenance"], 4).await?;
    let machine = set(&l, json!({})).await?["machine"].clone();
    set(&l, json!({"machine":machine,"reclaim_on_capacity":false})).await?;
    api(&l.host, &create("n-b")).await?;
    ensure!(
        frames(&mut l.ws, 2500).await?.is_empty(),
        "it gave its place"
    );
    set(&l, json!({"machine":machine,"reclaim_on_capacity":true})).await?;
    ensure!(frames(&mut l.ws, 2500).await?.is_empty(), "just used");
    quiet_for(&l, 59)?;
    ensure!(frames(&mut l.ws, 2500).await?.is_empty(), "under an hour");
    quiet_for(&l, 61)?;
    let sleep = workers::next(&mut l.ws, "hibernate_session").await?;
    assert_eq!(sleep["session_id"], "n-a");
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_quiet_session_is_updated_when_its_machine_says_so() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    hibernate::install_next(&l)?;
    configured(&mut l, &["maintenance", "automatic_updates"], 4).await?;
    let machine = set(&l, json!({})).await?["machine"].clone();
    quiet_for(&l, 241)?;
    ensure!(frames(&mut l.ws, 2500).await?.is_empty(), "switched off");
    let on = set(&l, json!({"machine":machine,"auto_update":true})).await?;
    assert_eq!(on["auto_update"], true);
    workers::next(&mut l.ws, "hibernate_session").await?;
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_stored_choice_updates_nobody_while_the_switches_are_off() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    hibernate::install_next(&l)?;
    configured(&mut l, &["maintenance", "automatic_updates"], 4).await?;
    let machine = set(&l, json!({})).await?["machine"].clone();
    set(&l, json!({"machine":machine,"auto_update":true})).await?;
    with(&mut l, &json!({"maintenance":false}), 4).await?;
    assert_eq!(ask(&l, json!({})).await?.0, 404);
    quiet_for(&l, 241)?;
    ensure!(
        frames(&mut l.ws, 4000).await?.is_empty(),
        "a hidden choice ended it"
    );
    // The choice is still there when they come back.
    configured(&mut l, &["maintenance"], 4).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    l.host.stop().await
}

/// What the way back asks the release that runs now about a stopped copy.
fn accepts(l: &Lab, binary: &Path) -> Result<()> {
    let copy = tempfile::tempdir()?;
    let ledger = copy.path().join("ledger");
    std::os::unix::fs::DirBuilderExt::mode(&mut fs::DirBuilder::new(), 0o700).create(&ledger)?;
    for file in fs::read_dir(l.root().join("ledger"))? {
        let file = file?;
        fs::copy(file.path(), ledger.join(file.file_name()))?;
    }
    for suffix in ["", ".lock"] {
        fs::copy(
            l.root().join(format!("witness{suffix}")),
            copy.path().join(format!("generation{suffix}")),
        )?;
    }
    fs::copy(&l.cfg, copy.path().join("config"))?;
    let out = std::process::Command::new(binary)
        .arg("--check-return")
        .arg(copy.path())
        .output()?;
    let said = String::from_utf8_lossy(&out.stderr);
    ensure!(out.status.success(), "{said}");
    Ok(())
}

/// Every switch was used and a notice of a used-up limit still waits. The
/// release that runs now takes the ledger, goes on with its own notices and
/// deletes for good. After going forward again the choices are still there.
#[tokio::test]
#[ignore = "requires ROLLBACK_SERVICE and the staged Pack"]
async fn the_release_that_runs_ignores_used_switches() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let old = PathBuf::from(std::env::var_os("ROLLBACK_SERVICE").context("no rollback binary")?);
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    let key = l.root().join("push-key");
    fs::write(&key, [9; 32])?;
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600))?;
    let push = json!({"private_key_file":key,"subject":"mailto:test@example.invalid","origins":["https://push.invalid"]});
    with(&mut l, &json!({ "push": push }), 4).await?;
    let before = fs::read(&l.cfg)?;
    configured(&mut l, &["maintenance", "supervisor"], 4).await?;
    let after = fs::read(&l.cfg)?;
    let person = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (_, body) = l.host.request("/v1/push", None, &person).await?;
    let public = serde_json::from_str::<Value>(&body)?["public_key"].clone();
    let device = json!({"tag":"subscribe","operation":"sub","endpoint":"https://push.invalid/device","keys":{"p256dh":public,"auth":"AAAAAAAAAAAAAAAAAAAAAA"}});
    let watch = json!({"session":"n-a","enabled":true});
    for (path, body) in [("/v1/push", device), ("/v1/supervisor", watch)] {
        let (code, text) = l
            .host
            .request(path, Some(&body.to_string()), &person)
            .await?;
        ensure!(code == 200, "{path} {code} {text}");
    }
    let machine = set(&l, json!({})).await?["machine"].clone();
    let chosen =
        set(&l, json!({"machine":machine,"memory_reclaim":true,"reclaim_on_capacity":false})).await?;
    l.host.child.kill().await?;

    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        r#"INSERT INTO service_about_layout SELECT 'push-limit:ab:'||generation,0,generation,'{"session":"n-a","kind":"limit"}' FROM push_devices;
        INSERT INTO push_queue(generation,body) SELECT generation,CAST('{"session":"n-a","kind":"failed"}' AS BLOB) FROM push_devices;"#,
    )?;
    fs::write(&l.cfg, &before)?;
    accepts(&l, &old)?;
    l.host = Process::start_with(&l.cfg, &old).await?;
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 4)]).await?;
    timeout(Duration::from_secs(8), async {
        while db.query_row("SELECT EXISTS(SELECT 1 FROM push_queue)", [], |r| {
            r.get::<_, bool>(0)
        })? {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        anyhow::Ok(())
    })
    .await
    .context("its own notice is held up")??;
    trash::soon(&l.host, &trash::change("trash", "away")).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    send(&mut l.ws, json!({"type":"snapshot","worker":slept(&l.start, 4)})).await?;
    let gone = purge::erased(&l.host, "n-a").await?;
    assert_eq!(gone["gone"][0]["session"], "n-a");
    l.host.child.kill().await?;

    fs::write(&l.cfg, &after)?;
    l.host = Process::start(&l.cfg).await?;
    assert_eq!(set(&l, json!({})).await?, chosen);
    l.host.stop().await
}
