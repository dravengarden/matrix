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
    l.host.stop().await
}

// Install the next synthetic release while the prior worker keeps its turn.
fn install_next(l: &Lab) -> Result<String> {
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
    api(&l.host, &ask("next", true)).await?;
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
