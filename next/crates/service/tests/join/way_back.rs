//! The release that runs now takes over a ledger that this one has written, with
//! every setting off that it does not know. It must do all of its work there. A
//! single table without a row already made it refuse every permanent deletion.
use super::*;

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
    rest(&mut l, 7, "still ending").await?;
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
