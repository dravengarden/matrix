use super::*;

fn ask(session: &str, query: &str) -> String {
    json!({"session":session,"query":query}).to_string()
}
pub(super) async fn answer(
    ws: &mut Socket,
    id: &Value,
    accepted: bool,
    value: Value,
) -> Result<()> {
    let mut event = json!({"event":"adapter_response","request_id":id,"accepted":accepted});
    event[if accepted { "payload" } else { "detail" }] = value;
    let frame = json!({"type":"event","event":event}).to_string();
    ws.send(Message::Text(frame.into())).await?;
    Ok(())
}
async fn asked(ws: &mut Socket, query: &str) -> Result<Value> {
    let payload = json!({"root":"/worktrees/n-a","type":"search","query":query,"limit":20});
    asked_for(ws, payload).await
}
pub(super) async fn asked_for(ws: &mut Socket, payload: Value) -> Result<Value> {
    // The link may ask about the worker first.
    let mut frame = read(ws).await?;
    while frame["type"] != "command" {
        frame = read(ws).await?;
    }
    let command = &frame["command"];
    assert_eq!(command["command"], "adapter_request", "{command}");
    assert_eq!(command["adapter"], "code");
    assert_eq!(command["payload"], payload);
    Ok(command["request_id"].clone())
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn files_are_searched_in_the_own_checkout_only() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = projects::config(root.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["file_search"] = json!(["elsewhere"]);
    fs::write(&cfg, data.to_string())?;
    assert!(Config::read(&cfg).is_err(), "an unknown Machine");
    data.as_object_mut().unwrap().remove("file_search");
    fs::write(&cfg, data.to_string())?;

    let mut host = Process::start(&cfg).await?;
    let person = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &projects::create("n-a")).await?;
    let summary = json!({"tag":"history","session":"n-a"});
    let work = projects::request(&mut ws, "n-a").await?;
    projects::reply(&mut ws, work, "/worktrees/n-a", true).await?;
    read(&mut ws).await?;
    // Not offered, so neither shown nor answered.
    assert!(api(&host, &summary).await?["summary"]["files"].is_null());
    let (status, _) = host
        .request("/v1/files", Some(&ask("n-a", "")), &person)
        .await?;
    assert_eq!(status, 409);

    host.child.kill().await?;
    data["file_search"] = json!(["fixture"]);
    fs::write(&cfg, data.to_string())?;
    let host = Process::start(&cfg).await?;
    assert_eq!(api(&host, &summary).await?["summary"]["files"], true);
    // A page from before this field would refuse the whole answer.
    let old = api_reading(&host, &summary, "other").await?;
    assert_eq!(old["summary"].get("files"), None);
    let rows = api_reading(&host, &json!({"tag":"list"}), "other").await?;
    assert_eq!(rows["sessions"][0]["session"], "n-a");
    assert_eq!(rows["sessions"][0].get("files"), None);
    let (status, body) = host
        .request("/v1/files", Some(&ask("n-a", "")), &person)
        .await?;
    assert_eq!(status, 503, "{body}");
    let mut ws = online(&host, &key, &enc).await?;

    let token = admin(&cfg, "issue", "session", "n-a").await?;
    let agent = format!("Authorization: Bearer {token}\r\n");
    let long = "x".repeat(257);
    for (request, headers, expected) in [
        (ask("n-a", ""), agent.as_str(), 403),
        (ask("n-b", ""), &person, 403),
        (ask("../n-a", ""), &person, 422),
        (ask("n-a", &long), &person, 422),
        (
            json!({"session":"n-a","query":"","root":"/"}).to_string(),
            &person,
            422,
        ),
    ] {
        let (status, body) = host.request("/v1/files", Some(&request), headers).await?;
        assert_eq!(status, expected, "{request} {body}");
    }

    let request = ask("n-a", "main rs");
    let (reply, sent) = tokio::join!(host.request("/v1/files", Some(&request), &person), async {
        let id = asked(&mut ws, "main rs").await?;
        // An answer to nobody changes nothing.
        answer(&mut ws, &json!("files-other"), false, json!("x")).await?;
        let found = json!({"type":"search","value":["src/main.rs","../secret","/etc/x"]});
        answer(&mut ws, &id, true, found).await
    });
    sent?;
    assert_eq!(reply?, (200, r#"{"files":["src/main.rs"]}"#.to_owned()));

    let request = ask("n-a", "x");
    let (reply, sent) = tokio::join!(host.request("/v1/files", Some(&request), &person), async {
        let id = asked(&mut ws, "x").await?;
        answer(&mut ws, &id, false, json!("no socket at /private/place")).await
    });
    sent?;
    let (status, body) = reply?;
    assert_eq!(status, 502);
    assert!(!body.contains("private"), "{body}");

    // A silent Machine holds no more than two searches of a session, and
    // neither these nor their late answers disturb its worker.
    let (first, second, third) = tokio::join!(
        host.request("/v1/files", Some(&request), &person),
        host.request("/v1/files", Some(&request), &person),
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            host.request("/v1/files", Some(&request), &person).await
        },
    );
    assert_eq!((first?.0, second?.0, third?.0), (504, 504, 429));
    let late = asked(&mut ws, "x").await?;
    asked(&mut ws, "x").await?;
    answer(
        &mut ws,
        &late,
        true,
        json!({"type":"search","value":["late"]}),
    )
    .await?;
    assert_eq!(host.request("/healthz", None, "").await?.0, 200);

    // A Machine that goes away ends the search at once.
    let start = std::time::Instant::now();
    let (reply, _) = tokio::join!(
        host.request("/v1/files", Some(&request), &person),
        async move {
            asked(&mut ws, "x").await.unwrap();
            drop(ws);
        }
    );
    assert_eq!(reply?.0, 503);
    assert!(start.elapsed() < Duration::from_secs(2));
    host.stop().await
}
