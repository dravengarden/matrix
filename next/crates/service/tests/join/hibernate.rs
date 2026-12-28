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
