//! The release that runs now takes over a ledger that this one has written, with
//! every setting off that it does not know. It must do all of its work there. A
//! single table without a row already made it refuse every permanent deletion.
use super::*;
use std::os::unix::fs::PermissionsExt;

/// What people use, as far as it needs no other program.
const ON: &[&str] = &[
    "activity",
    "access_modes",
    "session_options",
    "session_info",
    "message_pins",
    "mute",
    "folders",
    "folder_defaults",
    "folder_trash",
    "rename",
    "trash_children",
    "undo",
    "steer",
    "delivery_steer",
    "delivery_policy",
    "draft_order",
    "fork",
    "transcript_search",
    "transcript_follow",
    "agent_create",
    "agent_messages",
    "agent_widgets",
    "slash_commands",
    "settings_sign_out_all",
    "settings_about",
    "settings_agents",
    "settings_automations",
    "settings_layout",
    "settings_login",
    "settings_machines",
    "settings_providers",
    "settings_quota",
    "settings_usage",
];

async fn switch(l: &mut Lab, binary: &Path, workers: Vec<Value>) -> Result<()> {
    l.host.child.kill().await?;
    l.host = Process::start_with(&l.cfg, binary).await?;
    l.ws = line(&l.host, &l.key, &l.enc, workers).await?;
    Ok(())
}
/// The accounts and the other pages that a person opens.
async fn pages(l: &Lab) -> Result<()> {
    let mut bad = Vec::new();
    for page in ["about", "layout", "machines", "providers", "usage"] {
        let path = format!("/v1/settings/{page}");
        let (status, body) = l.host.request(&path, None, &person()).await?;
        if status != 200 {
            bad.push(format!("{path} {status} {body}"));
        }
    }
    for s in ["n-a", "n-b"] {
        let ask = json!({ "session": s }).to_string();
        let (status, body) = l
            .host
            .request("/v1/transcript", Some(&ask), &person())
            .await?;
        if status != 200 {
            bad.push(format!("transcript of {s} {status} {body}"));
        }
    }
    ensure!(bad.is_empty(), "{bad:#?}");
    Ok(())
}
async fn backed_up(l: &Lab) -> Result<()> {
    let result = l.root().join("backups/backup-result");
    timeout(Duration::from_secs(10), async {
        while !result.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("waiting for the backup")?;
    ensure!(fs::read_to_string(&result)?.trim() == "ok");
    for file in fs::read_dir(l.root().join("backups"))? {
        let name = file?.file_name();
        ensure!(
            !name.to_string_lossy().contains(".needs-newer."),
            "{name:?}"
        );
    }
    Ok(())
}
/// The question that the way back asks the older program about a stopped copy.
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
    let out = Command::new(binary)
        .arg("--check-return")
        .arg(copy.path())
        .output()?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires ROLLBACK_SERVICE and the staged Pack"]
async fn the_release_that_runs_does_all_its_work_on_this_ledger() -> Result<()> {
    let old = PathBuf::from(std::env::var_os("ROLLBACK_SERVICE").context("no rollback binary")?);
    let mut l = shelf().await?;
    l.host.child.kill().await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    for flag in ON {
        cfg[*flag] = json!(true);
    }
    cfg["agent_calls"] = json!({"mode":"tasks"});
    fs::write(&l.cfg, cfg.to_string())?;
    l.host = Process::start(&l.cfg).await?;
    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 4)]).await?;
    two(&mut l).await?;
    rest(&mut l, 7).await?;
    let next = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(next["session"]["session_id"], "n-b");
    confirmed_sleep(l.root()).await?;
    pages(&l).await?;
    backed_up(&l).await?;
    l.host.child.kill().await?;
    accepts(&l, &old)?;
    fs::remove_file(l.root().join("backups/backup-result"))?;

    // The older one: start, read, send.
    l.host = Process::start_with(&l.cfg, &old).await?;
    let mut other = snapshot(&next);
    other["worker_epoch"] = json!("other");
    other["generation"] = next["session"]["generation"].clone();
    l.ws = line(&l.host, &l.key, &l.enc, vec![other.clone()]).await?;
    pages(&l).await?;
    backed_up(&l).await?;
    let say = |seq: u64, event: Value| json!({"type":"worker_event","session_id":"n-b","worker_epoch":"other","runtime_seq":seq,"event":event});
    send(
        &mut l.ws,
        say(1, json!({"event":"status","state":"running"})),
    )
    .await?;
    send(
        &mut l.ws,
        say(
            2,
            json!({"event":"agent_session_id","agent_session_id":"thread-b","materialized":true}),
        ),
    )
    .await?;
    let on_b =
        |tag: &str, operation: &str| json!({"tag":tag,"session":"n-b","operation":operation});
    let mut prompt = on_b("prompt", "back");
    prompt["text"] = json!("sent by the older release");
    soon(&l.host, &prompt).await?;
    let sent = workers::next(&mut l.ws, "prompt").await?;
    assert_eq!(sent["content"][0]["text"], "sent by the older release");
    let id = &sent["command_id"];
    send(
        &mut l.ws,
        say(
            3,
            json!({"event":"turn_started","command_id":id,"turn_id":id}),
        ),
    )
    .await?;
    send(
        &mut l.ws,
        say(
            4,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
    )
    .await?;

    // What this release moved to the Trash is deleted for good by the older one.
    assert_eq!(erased(&l.host, "n-a").await?["gone"][0]["session"], "n-a");
    // Trash, back again, Trash, deleted for good: all by the older one.
    soon(&l.host, &on_b("trash", "away-b")).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    other["state"] = json!("exited");
    other["exit_detail"] = json!("hibernated");
    other["last_runtime_seq"] = json!(4);
    other["agent_session_id"] = json!("thread-b");
    send(&mut l.ws, json!({"type":"snapshot","worker":other})).await?;
    soon(&l.host, &on_b("restore_shown", "back-b")).await?;
    let page = history(&l.host, "n-b").await?;
    assert!(page["summary"]["trashed_ms"].is_null(), "{page}");

    // And forward again. Nothing is lost and nothing comes back.
    switch(&mut l, Path::new(BIN), vec![]).await?;
    let page = history(&l.host, "n-b").await?;
    assert!(
        page.to_string().contains("sent by the older release"),
        "{page}"
    );
    refused(&l.host, &create("n-a"), "deleted permanently").await?;
    soon(&l.host, &on_b("trash", "again-b")).await?;
    switch(&mut l, &old, vec![]).await?;
    assert_eq!(erased(&l.host, "n-b").await?["gone"][0]["session"], "n-b");
    l.host.stop().await
}

async fn chosen(l: &Lab, ask: &Value) -> Result<Value> {
    let (code, text) = l
        .host
        .request("/v1/maintenance", Some(&ask.to_string()), &person())
        .await?;
    ensure!(code == 200, "{code} {text}");
    Ok(serde_json::from_str::<Value>(&text)?["machines"][0].clone())
}

/// Every switch was used and a notice of a used-up limit still waits. The
/// release that runs now takes the ledger, goes on with its own notices and
/// deletes for good. After going forward again the choices are still there.
#[tokio::test]
#[ignore = "requires ROLLBACK_SERVICE and the staged Pack"]
async fn the_release_that_runs_ignores_used_switches() -> Result<()> {
    let old = PathBuf::from(std::env::var_os("ROLLBACK_SERVICE").context("no rollback binary")?);
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    let key = l.root().join("push-key");
    fs::write(&key, [9; 32])?;
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600))?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["push"] = json!({"private_key_file":key,"subject":"mailto:test@example.invalid","origins":["https://push.invalid"]});
    let before = cfg.to_string();
    cfg["maintenance"] = json!(true);
    cfg["supervisor"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    let alive = vec![worker(&l.start, 4)];
    switch(&mut l, Path::new(BIN), alive).await?;
    let (_, body) = l.host.request("/v1/push", None, &person()).await?;
    let public = serde_json::from_str::<Value>(&body)?["public_key"].clone();
    let device = json!({"tag":"subscribe","operation":"sub","endpoint":"https://push.invalid/device","keys":{"p256dh":public,"auth":"AAAAAAAAAAAAAAAAAAAAAA"}});
    let watch = json!({"session":"n-a","enabled":true});
    for (path, body) in [("/v1/push", device), ("/v1/supervisor", watch)] {
        let (code, text) = l
            .host
            .request(path, Some(&body.to_string()), &person())
            .await?;
        ensure!(code == 200, "{path} {code} {text}");
    }
    let machine = chosen(&l, &json!({})).await?["machine"].clone();
    let wish = json!({"machine":machine,"memory_reclaim":true,"reclaim_on_capacity":false});
    let set = chosen(&l, &wish).await?;
    assert_eq!(set["memory_reclaim"], true);
    l.host.child.kill().await?;

    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        r#"INSERT INTO service_about_layout SELECT 'push-limit:ab:'||generation,9000000000000,generation,'{"session":"n-a","kind":"limit"}' FROM push_devices;
        INSERT INTO push_queue(generation,body) SELECT generation,CAST('{"session":"n-a","kind":"failed"}' AS BLOB) FROM push_devices;"#,
    )?;
    fs::write(&l.cfg, &before)?;
    accepts(&l, &old)?;
    let alive = vec![worker(&l.start, 4)];
    switch(&mut l, &old, alive).await?;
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
    soon(&l.host, &change("trash", "away")).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start, 4)}),
    )
    .await?;
    let gone = erased(&l.host, "n-a").await?;
    assert_eq!(gone["gone"][0]["session"], "n-a");
    l.host.child.kill().await?;

    fs::write(&l.cfg, cfg.to_string())?;
    l.host = Process::start(&l.cfg).await?;
    assert_eq!(chosen(&l, &json!({})).await?, set);
    // The older service leaves this row with the ID of the deleted session.
    let waits: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_about_layout WHERE owner GLOB 'push-limit:*')",
        [],
        |r| r.get(0),
    )?;
    ensure!(!waits, "a notice of a deleted session still waits");
    l.host.stop().await
}
