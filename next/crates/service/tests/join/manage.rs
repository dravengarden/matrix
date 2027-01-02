use super::*;

async fn history(host: &Process) -> Result<Value> {
    api(host, &json!({"tag":"history","session":"n-a"})).await
}
fn rename(operation: &str, title: &str) -> Value {
    json!({"tag":"rename","session":"n-a","operation":operation,"title":title})
}

#[tasks::test]
#[ignore = "staged session Pack"]
async fn manage_info_is_for_a_person_and_an_offer() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    let mut host = Process::start(&cfg).await?;
    let create = json!({"tag":"create","session":"n-a","provider":"codex","operation":"one"});
    api(&host, &create).await?;
    let info = json!({"tag":"info","session":"n-a"});
    assert!(api(&host, &info).await.is_err());
    host.child.kill().await?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["session_info"] = json!(true);
    fs::write(&cfg, data.to_string())?;
    let host = Process::start(&cfg).await?;
    let place = api(&host, &info).await?;
    assert_eq!(place["session"], "n-a");
    assert_eq!(place["account"], data["scope"]);
    assert!(place["directory"].is_null(), "{place}");
    let token = admin(&cfg, "issue", "session", "n-a").await?;
    let bearer = format!("Authorization: Bearer {token}\r\n");
    let (status, body) = host
        .request(service::PATH, Some(&info.to_string()), &bearer)
        .await?;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("person required"), "{body}");
    host.stop().await
}

#[tasks::test]
#[ignore = "staged session Pack"]
async fn manage_a_title_is_changed_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    let mut host = Process::start(&cfg).await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (_, body) = host.request("/v1/projects", None, &headers).await?;
    assert!(!body.contains("rename"), "{body}");
    let create = json!({"tag":"create","session":"n-a","provider":"codex","operation":"one"});
    api(&host, &create).await?;
    assert!(api(&host, &rename("two", "Mine")).await.is_err());

    host.child.kill().await?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["rename"] = json!(true);
    fs::write(&cfg, data.to_string())?;
    let mut host = Process::start(&cfg).await?;
    let (_, body) = host.request("/v1/projects", None, &headers).await?;
    assert_eq!(serde_json::from_str::<Value>(&body)?["rename"], true);
    let receipt = api(&host, &rename("two", "Mine")).await?;
    assert_eq!(receipt["tag"], "stored");
    assert_eq!(api(&host, &rename("two", "Mine")).await?, receipt);
    assert!(api(&host, &rename("two", "Other")).await.is_err());
    // Neither the operation of the creation nor a title that is none.
    assert!(api(&host, &rename("one", "Mine")).await.is_err());
    for title in [
        "",
        " Mine",
        "two\nlines",
        &"a".repeat(161),
        "\u{200b}\u{feff}",
        "a\u{202e}b",
    ] {
        assert!(api(&host, &rename("bad", title)).await.is_err());
    }
    let missing = json!({"tag":"rename","session":"n-b","operation":"two","title":"Mine"});
    assert!(api(&host, &missing).await.is_err());

    host.child.kill().await?;
    let host = Process::start(&cfg).await?;
    assert_eq!(history(&host).await?["summary"]["title"], "Mine");
    // Neither a prompt nor a late copy of the first change takes it back.
    api(
        &host,
        &json!({"tag":"prompt","session":"n-a","operation":"three","text":"first words"}),
    )
    .await?;
    api(&host, &rename("four", "Ours")).await?;
    api(&host, &rename("two", "Mine")).await?;
    assert_eq!(history(&host).await?["summary"]["title"], "Ours");
    host.stop().await
}

#[tasks::test]
#[ignore = "staged session Pack"]
async fn session_login_scope_is_person_only_and_negotiated() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    for field in ["settings_providers", "settings_login", "session_login"] {
        data[field] = json!(true);
    }
    fs::write(&cfg, data.to_string())?;
    let host = Process::start(&cfg).await?;
    api(
        &host,
        &json!({"tag":"create","session":"n-a","provider":"codex","operation":"one"}),
    )
    .await?;
    let q = json!({"tag":"history","session":"n-a"});
    assert!(api(&host, &q).await?["summary"]["login_scope"].is_null());
    assert_eq!(
        api_reading(&host, &q, "login_scope").await?["summary"]["login_scope"],
        data["scope"]
    );
    let token = admin(&cfg, "issue", "session", "n-a").await?;
    let headers = format!("Authorization: Bearer {token}\r\nmatrix-reads: login_scope\r\n");
    let (_, reply) = host
        .request(service::PATH, Some(&q.to_string()), &headers)
        .await?;
    assert!(!reply.contains("login_scope"));
    host.stop().await
}

#[tasks::test]
#[ignore = "staged session Pack"]
async fn create_keeps_the_title_without_a_second_request() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    let mut host = Process::start(&cfg).await?;
    let mut create = json!({"tag":"create","session":"n-a","provider":"codex","operation":"one",
        "title":"Typed in Create"});
    assert!(api(&host, &create).await.is_err());
    host.child.kill().await?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["rename"] = json!(true);
    fs::write(&cfg, data.to_string())?;
    let mut host = Process::start(&cfg).await?;
    for title in [" leading", "two\nlines", "a\u{202e}b"] {
        let mut invalid = create.clone();
        invalid["title"] = json!(title);
        assert!(api(&host, &invalid).await.is_err());
    }
    api(&host, &create).await?;
    host.child.kill().await?;
    let host = Process::start(&cfg).await?;
    assert_eq!(history(&host).await?["summary"]["title"], "Typed in Create");
    api(&host, &rename("later", "Edited")).await?;
    api(&host, &create).await?;
    create["title"] = json!("Changed request");
    assert!(api(&host, &create).await.is_err());
    assert_eq!(history(&host).await?["summary"]["title"], "Edited");
    host.stop().await
}

#[tasks::test]
#[ignore = "staged session Pack"]
async fn timings_are_taken_from_a_person_and_only_with_a_collector() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    let mut host = Process::start(&cfg).await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (_, body) = host.request("/v1/projects", None, &headers).await?;
    assert!(!body.contains("timings"), "{body}");
    let report = json!({"page":"0123456789abcdef","sent":1,"build":"b","engine":"blink",
        "platform":"ios","dropped":0,"events":[]})
    .to_string();
    let (status, _) = host.request("/v1/timings", Some(&report), &headers).await?;
    assert_eq!(status, 404);
    let create = json!({"tag":"create","session":"n-a","provider":"codex","operation":"one"});
    api(&host, &create).await?;
    host.child.kill().await?;

    // Nobody listens on this socket, and nobody notices.
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["timings"] = json!(root.path().join("nobody.sock"));
    fs::write(&cfg, data.to_string())?;
    let host = Process::start(&cfg).await?;
    let (_, body) = host.request("/v1/projects", None, &headers).await?;
    assert_eq!(serde_json::from_str::<Value>(&body)?["timings"], true);
    let (status, body) = host.request("/v1/timings", Some(&report), &headers).await?;
    assert_eq!(status, 204, "{body}");
    let (status, _) = host.request("/v1/timings", Some("{}"), &headers).await?;
    assert_eq!(status, 422);
    let token = admin(&cfg, "issue", "session", "n-a").await?;
    let bearer = format!("Authorization: Bearer {token}\r\n");
    let (status, _) = host.request("/v1/timings", Some(&report), &bearer).await?;
    assert_eq!(status, 403);
    // The page of settings asks whether records arrive. Here none can.
    let (status, body) = host.request("/v1/timings", None, &headers).await?;
    assert_eq!(status, 200);
    let told: Value = serde_json::from_str(&body)?;
    assert_eq!(
        (&told["arrived"], &told["last_ms"]),
        (&json!(0), &Value::Null)
    );
    let (status, _) = host.request("/v1/timings", None, &bearer).await?;
    assert_eq!(status, 403);
    host.stop().await
}
