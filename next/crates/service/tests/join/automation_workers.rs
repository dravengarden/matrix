use super::*;

async fn stage(root: &Path, gap: u64, ids: &[&str]) -> Result<PathBuf> {
    let cfg = projects::config(root)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["access_modes"] = json!(true);
    v["folders"] = json!(true);
    v["settings_automations"] = json!(true);
    v["account"]["policy"]["limits"]["sessions_at_once"] = json!(2);
    v["account"]["policy"]["start_gap_ms"] = json!(gap);
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    for id in ids {
        automation(&host,json!({"action":"stage","id":id,"operation":format!("stage-{id}"),"expected":0,
         "plan":{"account":"fixture","machine":"fixture","title":id,"project":"demo","text":format!("report {id}"),"every_ms":3600000,"window_ms":0}})).await?;
    }
    host.stop().await?;
    Ok(cfg)
}

async fn pair(root: &Path, gap: u64) -> Result<(PathBuf, Process, Socket)> {
    let cfg = stage(root, gap, &["a", "b"]).await?;
    activate(root)?;
    if gap > 1 {
        // A 12-second gap straddles the default 60-second deadline.
        Journal::open(&root.join("ledger"), &root.join("witness"))?.write_with(|tx| {
            tx.execute("UPDATE automations SET due=due-50000", [])?;
            Ok(())
        })?;
    }
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root).await?;
    let ws = online(&host, &key, &enc).await?;
    Ok((cfg, host, ws))
}

async fn command_or_prepare(ws: &mut Socket) -> Result<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    while tokio::time::Instant::now() < deadline {
        let Ok(frame) = timeout(Duration::from_secs(2), read(ws)).await else {
            continue;
        };
        let frame = frame?;
        let c = &frame["command"];
        if c["command"] == "adapter_request" {
            let s = c["payload"]["session_id"].as_str().context("no session")?;
            projects::reply(
                ws,
                c["request_id"].clone(),
                &format!("/worktrees/{s}"),
                true,
            )
            .await?;
        } else if frame["frame"]["command"]["command"].is_string() {
            return Ok(frame["frame"]["command"].clone());
        }
    }
    anyhow::bail!("no worker command")
}

fn id(start: &Value) -> &str {
    start["session"]["session_id"].as_str().unwrap()
}

fn alive(start: &Value) -> Value {
    let mut w = snapshot(start);
    w["generation"] = start["session"]["generation"].clone();
    w["last_runtime_seq"] = json!(2);
    w
}

async fn reconnect(host: &Process, root: &Path, starts: &[Value]) -> Result<Socket> {
    let mut ws = dial(host, &root.join("key"), &STANDARD.encode([1; 32])).await?;
    let hello = read(&mut ws).await?;
    read(&mut ws).await?;
    let mut inv = frame("runtime");
    inv["frame"]["controller_epoch"] = hello["controller_epoch"].clone();
    inv["frame"]["workers"] = json!(starts.iter().map(alive).collect::<Vec<_>>());
    ws.send(Message::Text(inv.to_string().into())).await?;
    Ok(ws)
}

async fn release_places(restart: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (cfg, mut host, mut ws) = pair(root, 1).await?;
    let starts = [
        command_or_prepare(&mut ws).await?,
        command_or_prepare(&mut ws).await?,
    ];
    let db = rusqlite::Connection::open(root.join("ledger/ledger.sqlite"))?;
    if restart {
        db.execute_batch("CREATE TRIGGER before_cleanup BEFORE INSERT ON service_ends BEGIN SELECT RAISE(ABORT,'before worker cleanup'); END;")?;
    }
    for name in ["a", "b"] {
        automation(
            &host,
            json!({"action":"pause","id":name,"operation":format!("pause-{name}"),"expected":2}),
        )
        .await?;
    }
    for start in &starts {
        assert_eq!(start["command"], "ensure_session");
        boot(&mut ws, id(start), start).await?;
        send(&mut ws, json!({"type":"snapshot","worker":alive(start)})).await?;
    }
    awaited(async {
        while db.query_row(
            // The returning inventory advertises both events as already
            // delivered. Cut only after the service persisted both Ready
            // frames, so the fixture does not owe it an event replay.
            "SELECT count(*) FROM automation_runs JOIN link_views USING(session)
             WHERE state='cancelled' AND json_extract(CAST(body AS TEXT),'$.ready') IS NOT NULL",
            [],
            |r| r.get::<_, u64>(0),
        )? != 2
        {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
    if restart {
        host.child.kill().await?;
        drop(ws);
        db.execute_batch("DROP TRIGGER before_cleanup")?;
        host = Process::start(&cfg).await?;
        ws = reconnect(&host, root, &starts).await?;
    }
    api(&host, &projects::create("n-ordinary")).await?;
    let mut stopped = std::collections::BTreeSet::new();
    let mut ordinary = false;
    awaited(async {
        while stopped.len() < 2 || !ordinary {
            let cmd = command_or_prepare(&mut ws).await?;
            match cmd["command"].as_str() {
                Some("hibernate_session") => {
                    let s = cmd["session_id"].as_str().unwrap();
                    assert!(stopped.insert(s.to_string()));
                    let start = starts.iter().find(|x| id(x) == s).context("wrong worker")?;
                    let mut w = alive(start);
                    w["state"] = json!("exited");
                    w["exit_detail"] = json!("hibernated");
                    send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
                }
                Some("ensure_session") => {
                    assert_eq!(id(&cmd), "n-ordinary");
                    ordinary = true;
                }
                _ => anyhow::bail!("unexpected command {}", cmd["command"]),
            }
        }
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("ordinary session did not regain the two occupied places")?;
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn two_unsent_runs_free_both_places() -> Result<()> {
    release_places(false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn restart_frees_both_places_after_cancellation() -> Result<()> {
    release_places(true).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn same_due_time_survives_start_spacing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, host, mut ws) = pair(dir.path(), 12000).await?;
    let mut prompts = std::collections::BTreeSet::new();
    let claim = "the second start comes after its gap of 12 s, not after the 60 s deadline";
    within(Duration::from_secs(35), claim, async {
        while prompts.len() < 2 {
            let cmd = command_or_prepare(&mut ws).await?;
            match cmd["command"].as_str() {
                Some("ensure_session") => boot(&mut ws, id(&cmd), &cmd).await?,
                Some("prompt") => {
                    assert!(prompts.insert(cmd["content"][0]["text"].as_str().unwrap().to_owned()))
                }
                _ => anyhow::bail!("unexpected command {}", cmd["command"]),
            }
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
    assert!(prompts.contains("report a") && prompts.contains("report b"));
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn previous_service_cannot_read_run_owners() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (host, ws, _, _) = due(root, false, false).await?;
    drop(ws);
    host.stop().await?;
    let refused = || -> Result<()> {
        let result = Command::new(BIN)
            .arg("--check-call-rollback")
            .arg(root.join("ledger"))
            .output()?;
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("automation run"));
        Ok(())
    };
    refused()?;
    Journal::open(&root.join("ledger"), &root.join("witness"))?.write_with(|tx| {
        tx.execute("DELETE FROM automation_runs", [])?;
        Ok(())
    })?;
    refused()
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn filing_alone_does_not_keep_a_worker() -> Result<()> {
    filed(false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn neither_taken_over_nor_claimed_workers_are_released() -> Result<()> {
    filed(true).await
}

async fn filed(used: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (cfg, mut host, mut ws) = pair(root, 1).await?;
    let starts = [
        command_or_prepare(&mut ws).await?,
        command_or_prepare(&mut ws).await?,
    ];
    let taken = id(&starts[0]);
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let file = json!({"operation":"take","change":{"tag":"file","sessions":[taken]}});
    assert_eq!(
        host.request("/v1/folders", Some(&file.to_string()), &headers)
            .await?
            .0,
        200
    );
    boot(&mut ws, id(&starts[1]), &starts[1]).await?;
    let sent = workers::next(&mut ws, "prompt").await?;
    assert_eq!(sent["session_id"], id(&starts[1]));
    for name in ["a", "b"] {
        automation(
            &host,
            json!({"action":"pause","id":name,"operation":format!("pause-{name}"),"expected":2}),
        )
        .await?;
    }
    let db = rusqlite::Connection::open(root.join("ledger/ledger.sqlite"))?;
    if used {
        // A durable person command, even before any Machine attempt.
        db.execute(
            "INSERT INTO service_ops VALUES(?,'command:personal',?,NULL)",
            (taken, serde_json::to_vec(&json!({"Person":"person"}))?),
        )?;
    }
    boot(&mut ws, taken, &starts[0]).await?;
    awaited(async {
        while !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM automation_runs JOIN link_views USING(session)
            JOIN service_places USING(session) WHERE session=? AND state='cancelled'
            AND json_extract(CAST(body AS TEXT),'$.ready') IS NOT NULL)",
            [taken],
            |r| r.get::<_, bool>(0),
        )? {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
    if !used {
        let end = workers::next(&mut ws, "hibernate_session").await?;
        assert_eq!(end["session_id"], taken);
        return host.stop().await;
    }
    host.child.kill().await?;
    drop(ws);
    // Even a stale terminal marker cannot overrule an actual prompt claim.
    Journal::open(&root.join("ledger"), &root.join("witness"))?.write_with(|tx| {
        tx.execute("UPDATE automation_runs SET state='blocked'", [])?;
        Ok(())
    })?;
    let host = Process::start(&cfg).await?;
    let mut ws = reconnect(&host, root, &starts).await?;
    assert!(
        timeout(Duration::from_secs(3), command_or_prepare(&mut ws))
            .await
            .is_err()
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM service_ends", [], |r| r
            .get::<_, u64>(0))?,
        0
    );
    host.stop().await
}

// One definition, two consecutive slow starts. Neither worker is eligible
// for a prompt once the original window has expired during boot.
#[tokio::test]
#[ignore = "staged Pack"]
async fn consecutive_expired_slots_end_before_an_ordinary_start() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let cfg = stage(root, 1, &["daily"]).await?;
    for n in 1..=2 {
        activate(root)?;
        Journal::open(&root.join("ledger"), &root.join("witness"))?.write_with(|tx| {
            tx.execute("UPDATE automations SET due=due-54000", [])?;
            Ok(())
        })?;
        let host = Process::start(&cfg).await?;
        let mut ws = if n == 1 {
            let (key, enc) = enroll(&host, root).await?;
            online(&host, &key, &enc).await?
        } else {
            reconnect(&host, root, &[]).await?
        };
        let start = command_or_prepare(&mut ws).await?;
        assert_eq!(start["command"], "ensure_session");
        tokio::time::sleep(Duration::from_secs(7)).await;
        boot(&mut ws, id(&start), &start).await?;
        let end = command_or_prepare(&mut ws).await?;
        assert_eq!(end["command"], "hibernate_session");
        assert_eq!(end["session_id"], id(&start));
        let mut w = alive(&start);
        w["state"] = json!("exited");
        w["exit_detail"] = json!("hibernated");
        send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
        let state = until(&host, "skipped").await?;
        assert_eq!(state["runs"].as_array().unwrap().len(), n);
        if n == 2 {
            api(&host, &projects::create("n-ordinary")).await?;
            let ordinary = command_or_prepare(&mut ws).await?;
            assert_eq!(id(&ordinary), "n-ordinary");
        }
        host.stop().await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_start_releases_only_its_idle_worker() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let cfg = stage(root, 1, &["daily"]).await?;
    let mut config: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    config["account"]["policy"]["limits"]["sessions_at_once"] = json!(1);
    fs::write(&cfg, config.to_string())?;
    activate(root)?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let start = command_or_prepare(&mut ws).await?;
    host.child.kill().await?;
    drop(ws);
    let host = Process::start(&cfg).await?;
    let mut ws = reconnect(&host, root, &[]).await?;
    until(&host, "unknown").await?;
    boot(&mut ws, id(&start), &start).await?;
    send(&mut ws, json!({"type":"snapshot","worker":alive(&start)})).await?;
    api(&host, &projects::create("n-ordinary")).await?;
    let end = command_or_prepare(&mut ws).await?;
    assert_eq!(end["command"], "hibernate_session");
    assert_eq!(end["session_id"], id(&start));
    let mut w = alive(&start);
    w["state"] = json!("exited");
    w["exit_detail"] = json!("hibernated");
    send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
    assert_eq!(id(&command_or_prepare(&mut ws).await?), "n-ordinary");
    let state = state_of(&host).await?;
    assert_eq!(state["runs"][0]["state"], "unknown");
    host.stop().await
}
