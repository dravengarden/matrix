//! The three switches of a Machine, as a person sets them.
use super::*;
use idle_recovery::*;
use std::collections::BTreeMap;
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
    with(
        l,
        &json!(names.iter().map(|n| (*n, true)).collect::<BTreeMap<_, _>>()),
        seq,
    )
    .await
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
        json!({"machine":machine,"memory_reclaim":false,"reclaim_on_capacity":false,"auto_update":false})
    );
    quiet_for(&l, 16)?;
    memory(&mut l, 512).await?;
    ensure!(frames(&mut l.ws, 2500).await?.is_empty(), "switched off");
    let on = set(&l, json!({"machine":machine,"memory_reclaim":true})).await?;
    assert_eq!(on["memory_reclaim"], true);
    assert_eq!(on["reclaim_on_capacity"], false, "the others stay");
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
async fn the_flag_alone_lets_a_place_go_at_once() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    configured(&mut l, &["maintenance"], 4).await?;
    assert_eq!(set(&l, json!({})).await?["reclaim_on_capacity"], false);
    api(&l.host, &create("n-b")).await?;
    let sleep = workers::next(&mut l.ws, "hibernate_session").await?;
    assert_eq!(sleep["session_id"], "n-a");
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
    let waits = history(&l.host, "n-b").await?["summary"]["start"]["reason"].clone();
    let rule = "Occupied by n-a. An idle session gives its place after 1 hour of rest.";
    ensure!(waits.as_str().is_some_and(|r| r.ends_with(rule)), "{waits}");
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
    quiet_for(&l, 241)?;
    // The third kill set the crash brake: nothing is automatic for its 10 s.
    let mut ended = false;
    for _ in 0..30 {
        let seen = frames(&mut l.ws, 1000).await?;
        ended = seen.iter().any(|f| f["command"] == "hibernate_session");
        if ended {
            break;
        }
    }
    ensure!(ended, "the choice did not come back");
    l.host.stop().await
}
