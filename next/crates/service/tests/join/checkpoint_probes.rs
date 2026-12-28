use super::*;

#[tokio::test]
#[ignore = "staged Pack"]
async fn rv_checkpoint_target() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path(), Some(600_000), 1)?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    for flag in ["steer", "delivery_steer", "checkpoint"] {
        settings[flag] = json!(true);
    }
    fs::write(&cfg, settings.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    let id = &prompt["command_id"];
    event(
        &mut ws,
        2,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
    )
    .await?;
    event(
        &mut ws,
        3,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    let target = json!({"worker_epoch":"w","turn_id":id});
    let ask = json!({"tag":"steer","operation":"one","session":"n-a","text":"more","prompt":"first","checkpoint":true,"target":target});
    let wait = async |offered: bool| {
        timeout(Duration::from_secs(6), async {
            loop {
                let page =
                    api_reading(&host, &json!({"tag":"history","session":"n-a"}), "delivery")
                        .await?;
                let steer = &page["summary"]["steer"];
                if steer["target"] == target && (steer["checkpoint"] == true) == offered {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        Ok::<_, anyhow::Error>(())
    };
    wait(false).await?;
    assert!(api(&host, &ask).await.is_err());
    let mut w = worker(&start, 3);
    w["current_turn_id"] = id.clone();
    w["delivery_controls"]["next_checkpoint"] = json!(true);
    send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
    wait(true).await?;
    for (w, t) in [("w", json!("previous")), ("other", id.clone())] {
        for cp in [false, true] {
            let mut stale = ask.clone();
            stale["operation"] = json!(format!("stale-{w}-{cp}"));
            stale["target"] = json!({"worker_epoch":w,"turn_id":t});
            stale["checkpoint"] = json!(cp);
            ensure!(
                api(&host, &stale).await.is_err(),
                "stale target accepted {stale}"
            );
        }
    }
    quiet(&mut ws).await?;
    assert_eq!(api(&host, &ask).await?["tag"], "accepted");
    let command = workers::next(&mut ws, "steer").await?;
    assert_eq!(command["turn_id"], *id);
    assert_eq!(command["next_checkpoint"], true);
    assert_eq!(api(&host, &ask).await?["tag"], "accepted");
    let mut changed = ask;
    changed["checkpoint"] = json!(false);
    assert!(api(&host, &changed).await.is_err());
    // The turn ends after the receipt. The next turn gets its own prompt and nothing else.
    event(&mut ws, 4, json!({"event":"update","update":{"sessionUpdate":"cowboy_steering_result","cmid":command["cmid"],"outcome":"injected"}})).await?;
    event(
        &mut ws,
        5,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    trash::soon(&host, &more("next")).await?;
    let p = workers::next(&mut ws, "prompt").await?;
    ensure!(p["content"][0]["text"] == "next");
    event(
        &mut ws,
        6,
        json!({"event":"turn_started","command_id":p["command_id"],"turn_id":p["command_id"]}),
    )
    .await?;
    quiet(&mut ws).await?;
    ensure!(api(&host, &json!({"tag":"steer","operation":"one","session":"n-a","text":"more","prompt":"first","checkpoint":true,"target":target})).await?["tag"] == "accepted");
    quiet(&mut ws).await?;
    println!("RV checkpoint stays with its turn");
    host.stop().await
}
