use super::*;
use idle_recovery::*;
use trash::{again, change, older, refused, soon};

async fn until_running(host: &Process) -> Result<()> {
    timeout(Duration::from_secs(5), async {
        while history(host, "n-a").await?["items"][0]["state"]["tag"] != "running" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    })
    .await?
}
async fn turn(l: &mut Lab, worker: &str, prompt: &Value) -> Result<()> {
    let id = &prompt["command_id"];
    for (seq, body) in [
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    ]
    .into_iter()
    .enumerate()
    {
        let seq = seq + if worker == "w" { 5 } else { 2 };
        send(&mut l.ws, json!({"type":"worker_event","session_id":"n-a","worker_epoch":worker,"runtime_seq":seq,"event":body})).await?;
    }
    Ok(())
}

async fn listed(host: &Process) -> Result<Value> {
    Ok(api(host, &json!({"tag":"list"})).await?["sessions"][0].clone())
}

/// The worker ends once and the next prompt starts the same conversation,
/// with a kill before one step.
async fn asleep(kill: usize) -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    until_running(&l.host).await?;
    refused(&l.host, &change("hibernate", "rest"), "a turn is running").await?;
    finish(&mut l).await?;
    let receipt = soon(&l.host, &change("hibernate", "rest")).await?;
    let alive = vec![worker(&l.start, 4)];
    let gone = vec![slept(&l.start, 4)];
    again(&mut l, kill == 0, alive).await?;
    let sleep = workers::next(&mut l.ws, "hibernate_session").await?;
    assert_eq!(sleep["expected_worker_epoch"], "w");
    if kill == 1 {
        again(&mut l, true, gone.clone()).await?;
    } else {
        send(&mut l.ws, json!({"type":"snapshot","worker":gone[0]})).await?;
    }
    timeout(Duration::from_secs(5), async {
        while history(&l.host, "n-a").await?["summary"]["worker"]["state"] != "ended" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    again(&mut l, kill == 2, gone).await?;
    // The list alone tells that it sleeps. The page opens few sessions.
    let row = listed(&l.host).await?;
    assert_eq!(row["worker"]["state"], "ended", "{row}");
    let detail = history(&l.host, "n-a").await?;
    assert_eq!(row["worker"], detail["summary"]["worker"]);
    assert!(row.get("again").is_none(), "{row}");
    refused(&l.host, &change("hibernate", "twice"), "not running").await?;
    assert_eq!(older(l.root())?, "");
    soon(&l.host, &more("later")).await?;
    let next = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(next["session"]["agent_session_id"], "thread");
    if kill == 3 {
        let mut started = worker(&next, 0);
        started["worker_epoch"] = json!("w2");
        started["generation"] = next["session"]["generation"].clone();
        again(&mut l, true, vec![started]).await?;
    }
    let prompt = workers::ready(&mut l.ws, &next, "w2").await?;
    assert_eq!(prompt["content"][0]["text"], "later");
    assert!(listed(&l.host).await?.get("worker").is_none());
    // Neither the old wish nor its late copy ends the new worker.
    assert_eq!(api(&l.host, &change("hibernate", "rest")).await?, receipt);
    turn(&mut l, "w2", &prompt).await?;
    quiet(&mut l.ws).await?;
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn hibernate_survives_a_kill_at_each_step() -> Result<()> {
    for kill in 0..5 {
        asleep(kill).await.context(format!("kill {kill}"))?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn hibernate_yields_to_a_newer_prompt() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    let (status, body) = l
        .host
        .request(
            service::PATH,
            Some(&change("hibernate", "agent").to_string()),
            &format!("Authorization: Bearer {token}\r\n"),
        )
        .await?;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("person required"), "{body}");
    // The Machine is away, so nothing can end before the prompt arrives.
    timeout(Duration::from_secs(5), async {
        while history(&l.host, "n-a").await?["items"][0]["state"]["tag"] != "ended" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    l.ws.close(None).await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    soon(&l.host, &change("hibernate", "rest")).await?;
    soon(&l.host, &more("later")).await?;
    let alive = vec![worker(&l.start, 4)];
    again(&mut l, true, alive).await?;
    let prompt = workers::next(&mut l.ws, "prompt").await?;
    assert_eq!(prompt["content"][0]["text"], "later");
    turn(&mut l, "w", &prompt).await?;
    quiet(&mut l.ws).await?;
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn reload_resumes_the_same_thread_once_after_proven_exit() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    until_running(&l.host).await?;
    let mut request = change("hibernate", "reload-one");
    request["reload"] = json!(true);
    refused(&l.host, &request, "a turn is running").await?;
    finish(&mut l).await?;
    api(&l.host, &pausing::pause("empty", true)).await?;
    let mark = pausing::pause_mark(&l).await?;
    let receipt = soon(&l.host, &request).await?;
    let sleep = workers::next(&mut l.ws, "hibernate_session").await?;
    assert_eq!(sleep["expected_worker_epoch"], "w");
    quiet(&mut l.ws).await?;
    let gone = vec![slept(&l.start, 4)];
    again(&mut l, true, gone).await?;
    let next = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(next["session"]["agent_session_id"], "thread");
    assert_eq!(api(&l.host, &request).await?, receipt);
    quiet(&mut l.ws).await?;
    assert_eq!(history(&l.host, "n-a").await?["summary"]["paused"], true);
    assert_eq!(pausing::pause_mark(&l).await?, mark);
    l.host.stop().await
}

// Install the next synthetic release while the prior worker keeps its turn.
pub(super) fn install_next(l: &Lab) -> Result<String> {
    let version = json!("99.0.0");
    let hash = |b: &[u8]| format!("sha256:{:x}", Sha256::digest(b));
    let target = hash(b"new release");
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    let read = |name: &str| -> Result<Value> {
        Ok(serde_json::from_slice(&fs::read(l.root().join(name))?)?)
    };
    let save = |name: &str, row: &Value| -> Result<String> {
        let bytes = serde_json::to_vec(row)?;
        fs::write(l.root().join(name), &bytes)?;
        Ok(hash(&bytes))
    };
    let mut grant = read("grant")?;
    let mut manifest = read("manifest.json")?;
    manifest["version"] = version.clone();
    grant["manifest_sha256"] = json!(save("manifest.json", &manifest)?);
    let mut release = read("release.json")?;
    release["release"]["plugin_version"] = version.clone();
    release["release"]["artifact_digest"] = json!(target);
    grant["release_sha256"] = json!(save("release.json", &release)?);
    save("grant", &grant)?;
    let mut plugin = read("provider/manifest.json")?;
    plugin["version"] = version.clone();
    save("provider/manifest.json", &plugin)?;
    let digest = Directory::read(&l.root().join("provider"))?
        .digest()
        .to_owned();
    cfg["plugins"][1]["digest"] = json!(digest);
    cfg["provider_kinds"][&digest] = json!("codex");
    cfg["account"]["provider_generation_digest"] = json!(target);
    cfg["account"]["provider_version"] = version;
    cfg["session_provider_update"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    Ok(target)
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn provider_update_after_a_turn_is_pinned_and_cancellable() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    until_running(&l.host).await?;
    let target = install_next(&l)?;
    let alive = vec![worker(&l.start, 3)];
    again(&mut l, true, alive).await?;
    let q = json!({"tag":"history","session":"n-a"});
    assert!(api(&l.host, &q).await?["summary"]["update"].is_null());
    let plan = api_reading(&l.host, &q, "update").await?["summary"]["update"].clone();
    assert_eq!(plan["target"], target);
    let ask = |op: &str, wait: bool| {
        json!({"tag":"hibernate","session":"n-a","operation":op,"reload":true,
        "update":{"source":plan["source"],"target":target,"epoch":plan["epoch"],"when_idle":wait}})
    };
    let mut wrong = ask("wrong", true);
    wrong["update"]["target"] = json!("other");
    assert_ne!(
        api(&l.host, &wrong).await.ok().map(|r| r["tag"].clone()),
        Some(json!("stored"))
    );
    api(&l.host, &ask("later", true)).await?;
    assert_eq!(
        api_reading(&l.host, &q, "update").await?["summary"]["update"]["scheduled"],
        true
    );
    api(&l.host, &ask("cancel", false)).await?;
    assert_eq!(
        api_reading(&l.host, &q, "update").await?["summary"]["update"]["scheduled"],
        false
    );
    api(&l.host, &pausing::pause("empty", true)).await?;
    let mark = pausing::pause_mark(&l).await?;
    api(&l.host, &ask("next", true)).await?;
    quiet(&mut l.ws).await?;
    assert!(states(&l).await?["updating"].is_null());
    finish(&mut l).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    let now = states(&l).await?["updating"].clone();
    assert_eq!(now["source"], plan["current"], "{now}");
    assert_eq!(now["target"], plan["version"]);
    assert_eq!(now["automatic"], true);
    assert!(now["since"].as_u64() > Some(0));
    let gone = vec![slept(&l.start, 4)];
    again(&mut l, true, gone).await?;
    let next = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(next["session"]["agent_session_id"], "thread");
    assert_eq!(next["session"]["provider_generation_digest"], target);
    quiet(&mut l.ws).await?;
    assert_eq!(history(&l.host, "n-a").await?["summary"]["paused"], true);
    assert_eq!(pausing::pause_mark(&l).await?, mark);
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn automatic_release_survives_restart_and_waits_for_idle() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    until_running(&l.host).await?;
    let q = json!({"tag":"history","session":"n-a"});
    let set = |op: &str, revision: u64, enabled: bool| json!({"tag":"hibernate","session":"n-a","operation":op,"automatic":{"revision":revision,"enabled":enabled}});
    assert!(api(&l.host, &set("off", 0, true)).await.is_err());
    let target = install_next(&l)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["automatic_updates"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    let alive = vec![worker(&l.start, 3)];
    again(&mut l, true, alive).await?;
    api(&l.host, &set("enable", 0, true)).await?;
    api(&l.host, &set("disable", 1, false)).await?;
    assert!(api(&l.host, &set("stale", 0, true)).await.is_err());
    api(&l.host, &set("enable2", 2, true)).await?;
    assert_eq!(
        api_reading(&l.host, &q, "automatic").await?["summary"]["automatic"],
        json!({"enabled":true,"revision":3})
    );
    quiet(&mut l.ws).await?;
    finish(&mut l).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    let gone = vec![slept(&l.start, 4)];
    again(&mut l, true, gone).await?;
    let next = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(next["session"]["agent_session_id"], "thread");
    assert_eq!(next["session"]["provider_generation_digest"], target);
    quiet(&mut l.ws).await?;
    l.host.stop().await
}

/// The everyday file of the old service moves every quiet session.
#[tokio::test]
#[ignore = "staged Pack"]
async fn automatic_for_everyone_after_four_quiet_hours() -> Result<()> {
    const MINUTE: u64 = 60_000;
    let mut l = lab_with(600_000, false, true).await?;
    until_running(&l.host).await?;
    let target = install_next(&l)?;
    let everyday = |l: &Lab, text: &str| -> Result<()> {
        let dir = l.root().join("config");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("new"), format!("schema = 1\n{text}"))?;
        Ok(fs::rename(
            dir.join("new"),
            dir.join("matrix-service.toml"),
        )?)
    };
    let quiet_for = |l: &Lab, ms: u64| -> Result<()> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
        let at = u64::try_from(now.as_millis())? - ms;
        let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        let set = "UPDATE service_activity SET changed=? WHERE session='n-a'";
        ensure!(db.execute(set, [at])? == 1);
        Ok(())
    };
    let on = "[plugins]\nauto_update_idle_sessions = true\nauto_update_idle_after = \"4h\"\n";
    finish(&mut l).await?;
    quiet(&mut l.ws).await?;
    everyday(&l, on)?;
    // The file alone does nothing: service.json allows it first.
    let alive = vec![worker(&l.start, 4)];
    again(&mut l, true, alive.clone()).await?;
    quiet_for(&l, 241 * MINUTE)?;
    ensure!(frames(&mut l.ws, 2500).await?.is_empty());
    quiet_for(&l, 0)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["automatic_updates"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    again(&mut l, true, alive).await?;
    // Used a while ago, or by nobody for longer than the limit of 12 h.
    for minutes in [0, 238, 721] {
        quiet_for(&l, minutes * MINUTE)?;
        ensure!(frames(&mut l.ws, 2500).await?.is_empty(), "{minutes}");
    }
    // An edit of the file counts without a restart.
    everyday(&l, "")?;
    ensure!(frames(&mut l.ws, 7000).await?.is_empty());
    quiet_for(&l, 241 * MINUTE)?;
    ensure!(frames(&mut l.ws, 2500).await?.is_empty());
    everyday(&l, on)?;
    let mut seen = vec![];
    for _ in 0..30 {
        seen = kinds_of(&frames(&mut l.ws, 300).await?);
        if !seen.is_empty() {
            break;
        }
    }
    assert_eq!(seen, ["hibernate_session"]);
    // It is not the session's own choice.
    let q = json!({"tag":"history","session":"n-a"});
    assert_eq!(
        api_reading(&l.host, &q, "automatic").await?["summary"]["automatic"],
        json!({"enabled":false,"revision":0})
    );
    let gone = vec![slept(&l.start, 4)];
    again(&mut l, true, gone).await?;
    let next = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(next["session"]["agent_session_id"], "thread");
    assert_eq!(next["session"]["provider_generation_digest"], target);
    quiet(&mut l.ws).await?;
    l.host.stop().await
}

async fn restart_with_offer(l: &mut Lab) -> Result<Value> {
    until_running(&l.host).await?;
    install_next(l)?;
    let alive = vec![worker(&l.start, 3)];
    again(l, true, alive).await?;
    let q = json!({"tag":"history","session":"n-a"});
    let plan = timeout(Duration::from_secs(5), async {
        loop {
            let p = api_reading(&l.host, &q, "update").await.unwrap()["summary"]["update"].clone();
            if !p.is_null() {
                break p;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await?;
    Ok(plan)
}
fn update_request(plan: &Value, op: &str, wait: Option<bool>) -> Value {
    let mut v = json!({"tag":"hibernate","session":"n-a","operation":op,"reload":true,
        "update":{"source":plan["source"],"target":plan["target"],"epoch":plan["epoch"]}});
    if let Some(w) = wait {
        v["update"]["when_idle"] = json!(w);
    }
    v
}

/// A question waits, then prompts wait: a scheduled update never interrupts them.
#[tokio::test]
#[ignore = "staged Pack"]
async fn provider_update_waits_for_question_and_queue() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    let plan = restart_with_offer(&mut l).await?;
    refused(
        &l.host,
        &update_request(&plan, "now", None),
        "turn is running",
    )
    .await?;
    api(&l.host, &update_request(&plan, "later", Some(true))).await?;
    event(&mut l.ws, 4, json!({"event":"permission_request","request_id":"ask","tool_call":{"title":"t"},"options":[{"optionId":"yes","name":"Yes","kind":"allow_once"},{"optionId":"no","name":"No","kind":"reject_once"}]})).await?;
    quiet(&mut l.ws).await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    quiet(&mut l.ws).await?;
    // a prompt waits behind the turn
    api(&l.host, &more("queued")).await?;
    event(
        &mut l.ws,
        5,
        json!({"event":"permission_resolved","request_id":"ask","option_id":"no"}),
    )
    .await?;
    let id = l.start["turn"].clone();
    event(
        &mut l.ws,
        6,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    // The waiting prompt goes to the present worker, first.
    let f = workers::next(&mut l.ws, "prompt").await?;
    assert_eq!(f["content"][0]["text"], "queued");
    quiet(&mut l.ws).await?;
    let id = &f["command_id"];
    event(
        &mut l.ws,
        7,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    event(
        &mut l.ws,
        8,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    // A prompt sent while the worker leaves is delivered exactly once, to the new release.
    api(&l.host, &more("during")).await?;
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,8)}),
    )
    .await?;
    let n = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(n["session"]["provider_generation_digest"], plan["target"]);
    assert_eq!(n["session"]["agent_session_id"], "thread");
    let p = workers::ready(&mut l.ws, &n, "w2").await?;
    assert_eq!(p["content"][0]["text"], "during");
    quiet(&mut l.ws).await?;
    l.host.stop().await
}

/// A held account cannot start a replacement worker.
#[tokio::test]
#[ignore = "staged Pack"]
async fn provider_update_does_not_replace_a_worker_while_held() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    let plan = restart_with_offer(&mut l).await?;
    api(&l.host, &update_request(&plan, "later", Some(true))).await?;
    let id = l.start["turn"].clone();
    event(&mut l.ws, 4, json!({"event":"turn_ended","turn_id":id,"stop_reason":r#"error: Internal error: {"codexErrorInfo":"usageLimitExceeded"}"#})).await?;
    let holds = wait_holds(&l.host).await?;
    for command in frames(&mut l.ws, 4000).await? {
        assert_ne!(command["command"], "ensure_session");
        assert_ne!(command["command"], "prompt");
    }
    assert!(
        api(&l.host, &update_request(&plan, "now", None))
            .await
            .is_err()
    );
    // The machine reports the worker gone: nothing may start while held.
    send(
        &mut l.ws,
        json!({"type":"snapshot","worker":slept(&l.start,4)}),
    )
    .await?;
    quiet(&mut l.ws).await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    quiet(&mut l.ws).await?;
    for h in holds {
        account_request(
            &l.host,
            json!({"tag":"release","id":h["id"],"reason":h["reason"]}),
        )
        .await?;
    }
    for command in frames(&mut l.ws, 3000).await? {
        assert_ne!(command["command"], "prompt");
    }
    l.host.stop().await
}

/// Immediate update; the service dies after the worker was told to end.
#[tokio::test]
#[ignore = "staged Pack"]
async fn provider_update_now_kill_each_step() -> Result<()> {
    for kill in 0..3 {
        let mut l = lab_with(600_000, false, true).await?;
        let plan = restart_with_offer(&mut l).await?;
        finish(&mut l).await?;
        let r = soon(&l.host, &update_request(&plan, "now", None)).await?;
        let alive = vec![worker(&l.start, 4)];
        again(&mut l, kill == 0, alive).await?;
        workers::next(&mut l.ws, "hibernate_session").await?;
        let gone = vec![slept(&l.start, 4)];
        if kill == 1 {
            again(&mut l, true, gone.clone()).await?;
        } else {
            send(&mut l.ws, json!({"type":"snapshot","worker":gone[0]})).await?;
        }
        let n = workers::next(&mut l.ws, "ensure_session").await?;
        assert_eq!(n["session"]["provider_generation_digest"], plan["target"]);
        // Also a service that died in between knows that it updates.
        let now = states(&l).await?["updating"].clone();
        assert_eq!(now["source"], plan["current"], "{now}");
        assert_eq!(now["automatic"], false);
        if kill == 2 {
            let mut started = worker(&n, 0);
            started["worker_epoch"] = json!("w2");
            started["generation"] = n["session"]["generation"].clone();
            again(&mut l, true, vec![started]).await?;
        }
        assert_eq!(api(&l.host, &update_request(&plan, "now", None)).await?, r);
        quiet(&mut l.ws).await?;
        l.host.stop().await?;
    }
    Ok(())
}

async fn enable_automatic(l: &mut Lab) -> Result<String> {
    until_running(&l.host).await?;

    let target = install_next(l)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["automatic_updates"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    let alive = vec![worker(&l.start, 3)];
    again(l, true, alive).await?;
    let token = admin(&l.cfg, "issue", "session", "n-a").await?;
    let set = |op: &str, revision: u64, enabled: bool| json!({"tag":"hibernate","session":"n-a","operation":op,"automatic":{"revision":revision,"enabled":enabled}});
    let r = l
        .host
        .request(
            service::PATH,
            Some(&set("agent", 0, true).to_string()),
            &format!("Authorization: Bearer {token}\r\n"),
        )
        .await?;
    ensure!(r.0 != 200, "agent switched it on {r:?}");
    api(&l.host, &set("on", 0, true)).await?;
    Ok(target)
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn automatic_question_queue_and_leaving() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    let target = enable_automatic(&mut l).await?;
    event(&mut l.ws, 4, json!({"event":"permission_request","request_id":"ask","tool_call":{"title":"t"},"options":[{"optionId":"yes","name":"Yes","kind":"allow_once"},{"optionId":"no","name":"No","kind":"reject_once"}]})).await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    quiet(&mut l.ws).await?;
    api(&l.host, &more("queued")).await?;
    event(
        &mut l.ws,
        5,
        json!({"event":"permission_resolved","request_id":"ask","option_id":"no"}),
    )
    .await?;
    let id = l.start["turn"].clone();
    event(
        &mut l.ws,
        6,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    let f = workers::next(&mut l.ws, "prompt").await?;
    assert_eq!(f["content"][0]["text"], "queued");
    quiet(&mut l.ws).await?;
    let id = &f["command_id"];
    event(
        &mut l.ws,
        7,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    event(
        &mut l.ws,
        8,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    api(&l.host, &more("during")).await?;
    let gone = vec![slept(&l.start, 8)];
    again(&mut l, true, gone).await?;
    let n = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(n["session"]["provider_generation_digest"], target);
    assert_eq!(n["session"]["agent_session_id"], "thread");
    let p = workers::ready(&mut l.ws, &n, "w2").await?;
    assert_eq!(p["content"][0]["text"], "during");
    quiet(&mut l.ws).await?;
    l.host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn automatic_hold_and_background() -> Result<()> {
    // The turn ends on a usage limit: the account is held, nothing may move.
    let mut l = lab_with(600_000, false, true).await?;
    enable_automatic(&mut l).await?;
    let id = l.start["turn"].clone();
    event(&mut l.ws, 4, json!({"event":"turn_ended","turn_id":id,"stop_reason":r#"error: Internal error: {"codexErrorInfo":"usageLimitExceeded"}"#})).await?;
    let holds = wait_holds(&l.host).await?;
    let seen = kinds_of(&frames(&mut l.ws, 4000).await?);
    ensure!(
        !seen
            .iter()
            .any(|k| k == "ensure_session" || k == "prompt" || k == "hibernate_session")
    );
    for h in holds {
        account_request(
            &l.host,
            json!({"tag":"release","id":h["id"],"reason":h["reason"]}),
        )
        .await?;
    }
    let seen = kinds_of(&frames(&mut l.ws, 3000).await?);
    assert_eq!(seen, ["hibernate_session"]);

    l.host.stop().await?;
    // A background task of the worker runs on after the turn.
    let mut l = lab_with(600_000, false, true).await?;
    enable_automatic(&mut l).await?;
    let id = l.start["turn"].clone();
    event(
        &mut l.ws,
        4,
        json!({"event":"update","update":{"sessionUpdate":"cowboy_background_tasks","count":1}}),
    )
    .await?;
    event(
        &mut l.ws,
        5,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    let seen = kinds_of(&frames(&mut l.ws, 4000).await?);
    ensure!(seen.is_empty());
    event(
        &mut l.ws,
        6,
        json!({"event":"update","update":{"sessionUpdate":"cowboy_background_tasks","count":0}}),
    )
    .await?;
    let seen = kinds_of(&frames(&mut l.ws, 4000).await?);
    assert_eq!(seen, ["hibernate_session"]);
    l.host.stop().await
}
fn kinds_of(f: &[Value]) -> Vec<String> {
    f.iter()
        .map(|v| v["command"].as_str().unwrap_or("?").to_owned())
        .collect()
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn automatic_failed_start_does_not_repeat() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    let target = enable_automatic(&mut l).await?;
    finish(&mut l).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    let gone = vec![slept(&l.start, 4)];
    again(&mut l, true, gone).await?;
    let n = workers::next(&mut l.ws, "ensure_session").await?;
    assert_eq!(n["session"]["provider_generation_digest"], target);
    // The new worker crashes before it is ready; the service is killed twice.
    let mut dead = snapshot(&n);
    dead["worker_epoch"] = json!("w2");
    dead["state"] = json!("crashed");
    send(&mut l.ws, json!({"type":"snapshot","worker":dead})).await?;
    let a = kinds_of(&frames(&mut l.ws, 3000).await?);
    let w = vec![dead.clone()];
    again(&mut l, true, w).await?;
    let b = kinds_of(&frames(&mut l.ws, 3000).await?);
    assert!(
        a.iter()
            .chain(&b)
            .all(|k| k != "prompt" && k != "ensure_session"),
        "{a:?} {b:?}"
    );
    // A person's prompt is not lost.
    api(&l.host, &more("after")).await?;
    let c = frames(&mut l.ws, 3000).await?;
    assert!(c.is_empty(), "{c:?}");
    let history = history(&l.host, "n-a").await?;
    assert_eq!(
        history["items"]
            .as_array()
            .context("items")?
            .iter()
            .filter(|item| item["text"] == "after")
            .count(),
        1
    );
    l.host.stop().await
}

#[path = "reload_probes.rs"]
mod reload_probes;

#[path = "refusals.rs"]
mod refusals;

async fn states(l: &Lab) -> Result<Value> {
    let q = json!({"tag":"history","session":"n-a"});
    Ok(api_reading(&l.host, &q, "child_states").await?["summary"].clone())
}

/// Only a turn without its own end was interrupted. Rest is no fault.
#[tokio::test]
#[ignore = "staged Pack"]
async fn an_exit_in_a_turn_is_told_from_rest() -> Result<()> {
    for finished in [false, true] {
        let mut l = lab_with(600_000, false, true).await?;
        until_running(&l.host).await?;
        let seq = if finished { 5 } else { 4 };
        let mut gone = slept(&l.start, seq);
        gone["exit_detail"] = json!("killed");
        if finished {
            finish(&mut l).await?;
        }
        assert!(states(&l).await?["broken"].is_null());
        let exit = json!({"event":"status","state":"exited","detail":"killed"});
        event(&mut l.ws, seq, exit).await?;
        send(&mut l.ws, json!({"type":"snapshot","worker":gone})).await?;
        let row = timeout(Duration::from_secs(5), async {
            loop {
                let row = states(&l).await?;
                if row["again"] == "offered" {
                    return Ok::<_, anyhow::Error>(row);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
        let want = if finished {
            Value::Null
        } else {
            json!("interrupted")
        };
        assert_eq!(row["broken"], want, "{row}");
        // An older page does not know the field.
        assert!(history(&l.host, "n-a").await?["summary"]["broken"].is_null());
        l.host.stop().await?;
    }
    Ok(())
}
