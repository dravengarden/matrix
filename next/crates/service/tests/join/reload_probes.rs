use super::*;

fn rv_reload(op: &str) -> Value {
    let mut r = change("hibernate", op);
    r["reload"] = json!(true);
    r
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn rv_reload_yields_to_prompt_and_second_device() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    timeout(Duration::from_secs(5), async {
        while history(&l.host, "n-a").await?["items"][0]["state"]["tag"] != "ended" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    l.ws.close(None).await?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let r = soon(&l.host, &rv_reload("one")).await?;
    refused(&l.host, &rv_reload("two"), "cannot restart").await?;
    let mut other = rv_reload("one");
    other["reload"] = json!(false);
    println!(
        "RV same op other meaning {:?}",
        api(&l.host, &other).await.map_err(|e| e.to_string())
    );
    ensure!(api(&l.host, &rv_reload("one")).await? == r);
    soon(&l.host, &more("later")).await?;
    let alive = vec![worker(&l.start, 4)];
    again(&mut l, true, alive).await?;
    let p = workers::next(&mut l.ws, "prompt").await?;
    ensure!(p["content"][0]["text"] == "later");
    turn(&mut l, "w", &p).await?;
    quiet(&mut l.ws).await?;
    l.host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn rv_reload_prompt_during_exit() -> Result<()> {
    // The prompt arrives after the exit order was sent, before the exit is known, with kills around.
    for kill in 0..4 {
        let mut l = lab_with(600_000, false, true).await?;
        finish(&mut l).await?;
        soon(&l.host, &rv_reload("one")).await?;
        workers::next(&mut l.ws, "hibernate_session").await?;
        soon(&l.host, &more("later")).await?;
        let gone = vec![slept(&l.start, 4)];
        if kill == 0 {
            send(&mut l.ws, json!({"type":"snapshot","worker":gone[0]})).await?;
        } else {
            again(&mut l, true, gone.clone()).await?;
        }
        let next = workers::next(&mut l.ws, "ensure_session").await?;
        ensure!(next["session"]["agent_session_id"] == "thread");
        if kill == 2 {
            let mut s = worker(&next, 0);
            s["worker_epoch"] = json!("w2");
            s["generation"] = next["session"]["generation"].clone();
            again(&mut l, true, vec![s]).await?;
        }
        let p = workers::ready(&mut l.ws, &next, "w2").await?;
        ensure!(p["content"][0]["text"] == "later");
        turn(&mut l, "w2", &p).await?;
        quiet(&mut l.ws).await?;
        ensure!(api(&l.host, &rv_reload("one")).await.is_ok());
        quiet(&mut l.ws).await?;
        l.host.stop().await?;
        println!("RV reload+prompt {kill} ok");
    }
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn rv_reload_then_trash_and_kill_between() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    soon(&l.host, &rv_reload("one")).await?;
    workers::next(&mut l.ws, "hibernate_session").await?;
    soon(&l.host, &change("trash", "away")).await?;
    let gone = vec![slept(&l.start, 4)];
    again(&mut l, true, gone.clone()).await?;
    quiet(&mut l.ws).await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    quiet(&mut l.ws).await?;
    soon(&l.host, &change("restore_shown", "back")).await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    quiet(&mut l.ws).await?;
    println!("RV trash cancels reload");
    // new: kill while the exit is known but the resume may be half done
    for ms in [0u64, 5, 15, 40, 100] {
        let mut l = lab_with(600_000, false, true).await?;
        finish(&mut l).await?;
        soon(&l.host, &rv_reload("one")).await?;
        workers::next(&mut l.ws, "hibernate_session").await?;
        let gone = vec![slept(&l.start, 4)];
        send(&mut l.ws, json!({"type":"snapshot","worker":gone[0]})).await?;
        tokio::time::sleep(Duration::from_millis(ms)).await;
        // Did the start reach the wire before the kill?
        let seen = timeout(Duration::from_millis(1), read(&mut l.ws)).await;
        println!(
            "RV reload kill at {ms}: before kill {:?}",
            seen.map(|f| f
                .map(|f| f["frame"]["command"]["command"].clone())
                .unwrap_or_default())
        );
        again(&mut l, true, gone).await?;
        let mut n = 0;
        let end = tokio::time::Instant::now() + Duration::from_millis(3500);
        while let Ok(Ok(f)) = tokio::time::timeout_at(end, read(&mut l.ws)).await {
            if f["frame"]["command"]["command"] == "ensure_session" {
                n += 1;
            }
        }
        let page = history(&l.host, "n-a").await?;
        println!(
            "RV starts after restart {n}, start {} worker {}",
            page["summary"]["start"], page["summary"]["worker"]
        );
        ensure!(n <= 1);
        l.host.stop().await?;
    }
    Ok(())
}
