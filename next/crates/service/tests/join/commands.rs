use super::*;
use idle_recovery::*;

fn list(names: &[&str]) -> Value {
    let commands: Vec<_> = names
        .iter()
        .map(|name| json!({"name":name,"description":"","input":null}))
        .collect();
    json!({"event":"update","update":{"sessionUpdate":"available_commands_update","availableCommands":commands}})
}
/// The position of the newest list once it is another one than before.
async fn after(host: &Process, before: &Value) -> Result<Value> {
    timeout(Duration::from_secs(5), async {
        loop {
            let page = history(host, "n-a").await?;
            let now = &page["summary"]["commands"];
            if now != before {
                return Ok(now.clone());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn the_newest_command_list_is_named_and_sent_as_a_prompt() -> Result<()> {
    let mut l = lab_with(600_000, false, false).await?;
    event(&mut l.ws, 4, list(&["status"])).await?;
    event(
        &mut l.ws,
        5,
        json!({"event":"turn_ended","turn_id":l.start["turn"],"stop_reason":"EndTurn"}),
    )
    .await?;
    timeout(Duration::from_secs(5), async {
        while history(&l.host, "n-a").await?["summary"]["last"] != 5 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    assert!(
        history(&l.host, "n-a").await?["summary"]["commands"].is_null(),
        "not offered"
    );
    l.host.child.kill().await?;
    // What an earlier release wrote: the frame without its kind.
    let db = rusqlite::Connection::open(l.root().join("ledger/ledger.sqlite"))?;
    assert_eq!(
        db.execute(
            "UPDATE service_frames SET kind=NULL WHERE kind='available_commands'",
            []
        )?,
        1
    );
    drop(db);
    let mut settings: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    settings["slash_commands"] = json!(true);
    fs::write(&l.cfg, settings.to_string())?;
    l.host = Process::start(&l.cfg).await?;
    let first = after(&l.host, &json!(0)).await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let position = first.as_u64().context("no list")?;
    let summary = json!({"tag":"history","session":"n-a"});
    let old = api_reading(&l.host, &summary, "files").await?;
    assert_eq!(old["summary"].get("commands"), None);
    let ask = json!({"session":"n-a","after":position-1,"limit":1}).to_string();
    let (_, body) = l
        .host
        .request("/v1/transcript", Some(&ask), &headers)
        .await?;
    let page: Value = serde_json::from_str(&body)?;
    let frame = page["events"][0]["frame"].as_str().context("no frame")?;
    assert!(frame.contains(r#""name":"status""#), "{frame}");

    l.ws = line(&l.host, &l.key, &l.enc, vec![worker(&l.start, 5)]).await?;
    event(&mut l.ws, 6, list(&["status", "$mine"])).await?;
    assert!(after(&l.host, &first).await?.as_u64() > Some(position));

    // Nothing that signs out or in goes to a worker, whoever writes it.
    let commands = |text: &str, session: &str, operation: &str| json!({"tag":"prompt","session":session,"operation":operation,"text":text});
    for (i, text) in ["/logout", " / LOGOUT now", "/mcp reconnect x"]
        .iter()
        .enumerate()
    {
        let error = api(&l.host, &commands(text, "n-a", &format!("no-{i}")))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("409") && error.contains("sign-in"),
            "{error}"
        );
    }
    let mut new = create("n-b");
    new["first"] = json!("/logout");
    assert!(api(&l.host, &new).await.is_err());
    quiet(&mut l.ws).await?;
    api(&l.host, &commands("/status", "n-a", "status")).await?;
    let sent = workers::next(&mut l.ws, "prompt").await?;
    assert!(sent.to_string().contains("/status"), "{sent}");
    l.host.stop().await
}
