use super::{
    files::{answer, asked_for},
    *,
};

/// Asks the page's question and lets the Machine give one answer.
async fn exchange(
    host: &Process,
    ws: &mut Socket,
    (path, question): (&str, &Value),
    payload: Value,
    (accepted, value): (bool, Value),
) -> Result<(u16, String)> {
    let person = person();
    let question = question.to_string();
    let (reply, sent) = tokio::join!(host.request(path, Some(&question), &person), async {
        let id = asked_for(ws, payload).await?;
        answer(ws, &id, accepted, value).await
    });
    sent?;
    reply
}
fn person() -> String {
    format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n")
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn a_checkout_is_shown_to_its_person_only() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = projects::config(root.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["file_view"] = json!(["elsewhere"]);
    fs::write(&cfg, data.to_string())?;
    assert!(Config::read(&cfg).is_err(), "an unknown Machine");
    data.as_object_mut().unwrap().remove("file_view");
    fs::write(&cfg, data.to_string())?;

    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &projects::create("n-a")).await?;
    let summary = json!({"tag":"history","session":"n-a"});
    let work = projects::request(&mut ws, "n-a").await?;
    projects::reply(&mut ws, work, "/worktrees/n-a", true).await?;
    read(&mut ws).await?;
    let tree = json!({"session":"n-a","path":"src"});
    let file = json!({"session":"n-a","path":"src/a.rs"});
    let none = api(&host, &summary).await?;
    assert!(none["summary"]["tree"].is_null() && none["summary"]["calls"].is_null());
    for (path, question) in [("/v1/tree", &tree), ("/v1/file", &file)] {
        let text = question.to_string();
        let (status, _) = host.request(path, Some(&text), &person()).await?;
        assert_eq!(status, 409, "not offered");
    }

    host.child.kill().await?;
    data["file_view"] = json!(["fixture"]);
    fs::write(&cfg, data.to_string())?;
    let host = Process::start(&cfg).await?;
    let shown = api(&host, &summary).await?;
    assert_eq!(shown["summary"]["tree"], true);
    assert!(shown["summary"]["folder"].is_null());
    let old = api_reading(&host, &summary, "files").await?;
    assert_eq!(old["summary"].get("tree"), None);
    let mut ws = online(&host, &key, &enc).await?;

    let token = admin(&cfg, "issue", "session", "n-a").await?;
    let agent = format!("Authorization: Bearer {token}\r\n");
    let own = person();
    for (path, question, headers, expected) in [
        ("/v1/tree", tree.clone(), &agent, 403),
        ("/v1/file", file.clone(), &agent, 403),
        ("/v1/file", json!({"session":"n-b","path":"a"}), &own, 403),
        ("/v1/file", json!({"session":"n-a","path":""}), &own, 422),
        (
            "/v1/file",
            json!({"session":"n-a","path":"a","root":"/"}),
            &own,
            422,
        ),
        (
            "/v1/tree",
            json!({"session":"n-a","path":"x".repeat(1025)}),
            &own,
            422,
        ),
    ] {
        let text = question.to_string();
        let (status, body) = host.request(path, Some(&text), headers).await?;
        assert_eq!(status, expected, "{question} {body}");
    }

    let asked = json!({"type":"tree","root":"/worktrees/n-a","path":"src"});
    let listed = json!({"entries":[{"name":"a.rs","directory":false}],"truncated":false});
    let shown = (true, listed.clone());
    let (status, body) =
        exchange(&host, &mut ws, ("/v1/tree", &tree), asked.clone(), shown).await?;
    assert_eq!(
        (status, serde_json::from_str::<Value>(&body)?),
        (200, listed)
    );
    for name in ["../x", "..", "a\nb"] {
        let wrong = json!({"entries":[{"name":name,"directory":false}],"truncated":false});
        let question = ("/v1/tree", &tree);
        let (status, _) = exchange(&host, &mut ws, question, asked.clone(), (true, wrong)).await?;
        assert_eq!(status, 502, "{name}");
    }

    let next = json!({"session":"n-a","path":"src/a.rs","offset":5,"revision":"r"});
    let asked =
        json!({"type":"file","root":"/worktrees/n-a","path":"src/a.rs","offset":5,"revision":"r"});
    let part = json!({"size":9,"revision":"r","text":"<script>","next":8,"media":"image/png"});
    let shown = (true, part.clone());
    let (status, body) =
        exchange(&host, &mut ws, ("/v1/file", &next), asked.clone(), shown).await?;
    assert_eq!((status, serde_json::from_str::<Value>(&body)?), (200, part));
    for (detail, expected) in [
        ("no such file here", 404),
        ("a file named like a secret stays closed", 403),
        ("the file has changed", 409),
        ("the file is too large", 413),
        ("too many file searches", 429),
        ("Code adapter is not configured on this Machine", 503),
        ("no socket at /private/place", 502),
    ] {
        let refusal = (false, json!(detail));
        let (status, body) =
            exchange(&host, &mut ws, ("/v1/file", &next), asked.clone(), refusal).await?;
        assert_eq!(status, expected, "{detail}");
        assert!(!body.contains("private"), "{body}");
    }
    for part in [
        json!({}),
        json!({"size":9,"revision":"r","text":"x".repeat(524_289)}),
    ] {
        let question = ("/v1/file", &next);
        let shown = (true, part);
        assert_eq!(
            exchange(&host, &mut ws, question, asked.clone(), shown)
                .await?
                .0,
            502
        );
    }

    // Changes have an offer of their own.
    let changes = json!({"session":"n-a","base":true});
    let diff = json!({"session":"n-a","path":"new.rs","old":"old.rs","base":true,"context":3,"whitespace":false});
    for (path, question) in [("/v1/changes", &changes), ("/v1/diff", &diff)] {
        let text = question.to_string();
        let (status, _) = host.request(path, Some(&text), &person()).await?;
        assert_eq!(status, 409, "not offered");
    }

    // The answer is a value for the page, also when somebody opens it.
    let mut stream = TcpStream::connect(host.addr).await?;
    let text = next.to_string();
    let request = format!(
        "POST /v1/file HTTP/1.1\r\nHost: {NAME}\r\n{own}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    stream.write_all(request.as_bytes()).await?;
    let id = asked_for(&mut ws, asked).await?;
    let part = json!({"size":9,"revision":"r","text":"<script>"});
    answer(&mut ws, &id, true, part).await?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).await?;
    let reply = reply.to_ascii_lowercase();
    for header in [
        "content-type: application/json",
        "x-content-type-options: nosniff",
        "cache-control: no-store",
    ] {
        assert!(reply.contains(header), "{header}\n{reply}");
    }

    // Nothing of a file is kept.
    host.stop().await?;
    for found in fs::read_dir(root.path())? {
        let path = found?.path();
        if path.is_file() {
            let bytes = fs::read(&path)?;
            assert!(
                !bytes.windows(8).any(|part| part == b"<script>"),
                "{path:?}"
            );
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn a_person_pins_a_file_as_it_is_now() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = projects::config(root.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["file_view"] = json!(["fixture"]);
    data["message_pins"] = json!(true);
    fs::write(&cfg, data.to_string())?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &projects::create("n-a")).await?;
    let work = projects::request(&mut ws, "n-a").await?;
    projects::reply(&mut ws, work, "/worktrees/n-a", true).await?;
    read(&mut ws).await?;

    let question = json!({"session":"n-a","path":"docs/plan.md","title":"Plan"});
    // Two parts of one revision. The second answer decides.
    async fn pin(
        host: &Process,
        ws: &mut Socket,
        question: &Value,
        second: Value,
    ) -> Result<(u16, Value)> {
        let (person, text) = (person(), question.to_string());
        let (reply, sent) =
            tokio::join!(host.request("/v1/pins/file", Some(&text), &person), async {
                let ask =
                    json!({"type":"file","root":"/worktrees/n-a","path":"docs/plan.md","offset":0});
                let id = asked_for(ws, ask.clone()).await?;
                let first = json!({"size":6,"revision":"r","text":"# P","next":3});
                answer(ws, &id, true, first).await?;
                let mut ask = ask;
                (ask["offset"], ask["revision"]) = (json!(3), json!("r"));
                let id = asked_for(ws, ask).await?;
                answer(ws, &id, true, second).await
            });
        sent?;
        let (status, body) = reply?;
        Ok((status, serde_json::from_str(&body).unwrap_or_default()))
    }
    let end = json!({"size":6,"revision":"r","text":"lan"});
    let changed = json!({"size":6,"revision":"s","text":"lan"});
    assert_eq!(pin(&host, &mut ws, &question, changed).await?.0, 409);
    let (status, done) = pin(&host, &mut ws, &question, end.clone()).await?;
    assert_eq!(
        (status, &done["text"], &done["doc"]["title"]),
        (200, &json!("# Plan"), &json!("Plan"))
    );
    assert_eq!(done["doc"]["presentation"]["path"], "docs/plan.md");
    // A lost answer, also of a service that died, makes no second pin.
    host.child.kill().await?;
    let host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &enc).await?;
    assert_eq!(
        pin(&host, &mut ws, &question, end).await?.1["doc"],
        done["doc"]
    );
    let post = async |path: &str, body: Value| -> Result<(u16, Value)> {
        let (status, body) = host
            .request(path, Some(&body.to_string()), &person())
            .await?;
        Ok((status, serde_json::from_str(&body).unwrap_or_default()))
    };
    let listed = post("/v1/pins/list", json!({"session":"n-a"})).await?;
    assert_eq!(listed.1, json!({"docs":[done["doc"]]}));
    let pin = json!({"id":done["doc"]["id"]});
    assert_eq!(
        post("/v1/pins/read", pin.clone()).await?.1["text"],
        "# Plan"
    );
    // The conversation has no card of it.
    let page = post("/v1/transcript", json!({"session":"n-a"})).await?;
    assert!(!page.1.to_string().contains("n-pin-"), "{page:?}");
    assert_eq!(post("/v1/pins/remove", pin.clone()).await?.0, 200);
    assert_eq!(post("/v1/pins/read", pin).await?.0, 409);
    let other = json!({"session":"n-b","path":"docs/plan.md"});
    assert_eq!(post("/v1/pins/file", other).await?.0, 403);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn changes_are_shown_when_offered() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = projects::config(root.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["worktree_view"] = json!(["fixture"]);
    data["repository_view"] = json!(["fixture"]);
    data["change_view"] = json!(["fixture"]);
    data["call_view"] = json!(true);
    fs::write(&cfg, data.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &projects::create("n-a")).await?;
    let work = projects::request(&mut ws, "n-a").await?;
    projects::reply(&mut ws, work, "/worktrees/n-a", true).await?;
    read(&mut ws).await?;
    let summary = json!({"tag":"history","session":"n-a"});
    let shown = api(&host, &summary).await?;
    assert_eq!(shown["summary"]["changes"], true);
    assert_eq!(shown["summary"]["calls"], true);
    let old = api_reading(&host, &summary, "changes").await?;
    assert_eq!(old["summary"].get("calls"), None);
    assert!(shown["summary"]["tree"].is_null());

    let current = api_reading(&host, &summary, "repository").await?;
    assert_eq!(current["summary"]["repository"], true);
    assert!(old["summary"].get("repository").is_none());
    let head = "a".repeat(40);
    let log = json!({"worktrees":[],"commits":[],"head":head,"truncated":false});
    let path = "/v1/repository/log";
    let request = json!({"session":"n-a"});
    let asked = json!({"type":"log","root":"/worktrees/n-a","worktrees":["/worktrees/n-a"]});
    let (code, body) = exchange(
        &host,
        &mut ws,
        (path, &request),
        asked,
        (true, {
            let mut reply = log.clone();
            reply["worktrees"] = json!([{"path":"/other","head":head}]);
            reply
        }),
    )
    .await?;
    assert_eq!(code, 200);
    assert_eq!(serde_json::from_str::<Value>(&body)?, log);
    let token = admin(&cfg, "issue", "session", "n-a").await?;
    let agent = format!("Authorization: Bearer {token}\r\n");
    assert_eq!(
        host.request(path, Some(&request.to_string()), &agent)
            .await?
            .0,
        403
    );
    assert_eq!(
        host.request(path, Some(r#"{"session":"n-a","root":"/"}"#), &person())
            .await?
            .0,
        422
    );
    let question = json!({"session":"n-a","base":true});
    let ask = ("/v1/changes", &question);
    let asked = json!({"type":"changes","root":"/worktrees/n-a","base":true});
    let entry = json!({"path":"new.rs","old":"old.rs","status":"renamed","added":1,"removed":0,"mark":"a1"});
    let list = json!({"entries":[entry],"truncated":false,"hidden":2,"base":true,"revision":"f0"});
    let answer = (true, list.clone());
    let (status, body) = exchange(&host, &mut ws, ask, asked.clone(), answer).await?;
    assert_eq!(
        (status, serde_json::from_str::<Value>(&body)?),
        (200, list.clone())
    );
    for (field, name) in [
        ("path", "../x"),
        ("path", "/etc/x"),
        ("old", "a/../../x"),
        ("old", "a\nb"),
    ] {
        let mut wrong = list.clone();
        wrong["entries"][0][field] = json!(name);
        let (status, _) = exchange(&host, &mut ws, ask, asked.clone(), (true, wrong)).await?;
        assert_eq!(status, 502, "{name}");
    }
    let (status, _) = exchange(
        &host,
        &mut ws,
        ask,
        asked,
        (false, json!("no repository here")),
    )
    .await?;
    assert_eq!(status, 404);

    let question = json!({"session":"n-a","path":"new.rs","old":"old.rs","base":false,"context":900,"whitespace":false});
    let asked = json!({"type":"diff","root":"/worktrees/n-a","path":"new.rs","old":"old.rs","base":false,"context":100,"whitespace":false});
    let diff = json!({"text":"+new\n","limited":false,"mark":"a1"});
    let ask = ("/v1/diff", &question);
    let (status, body) = exchange(&host, &mut ws, ask, asked, (true, diff.clone())).await?;
    assert_eq!((status, serde_json::from_str::<Value>(&body)?), (200, diff));
    Ok(())
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn extensions_use_the_registered_root_and_signed_machine_adapter() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = projects::config(root.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["pull_view"] = json!(["fixture"]);
    data["extension_view"] = json!(["fixture"]);
    fs::write(&cfg, data.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &projects::create("n-a")).await?;
    let work = projects::request(&mut ws, "n-a").await?;
    projects::reply(&mut ws, work, "/worktrees/n-a", true).await?;
    read(&mut ws).await?;
    let path = "/v1/extensions";
    let q = r#"{"session":"n-a"}"#;
    let headers = person();
    let token = admin(&cfg, "issue", "session", "n-a").await?;
    assert_eq!(
        host.request(path, Some(q), &format!("Authorization: Bearer {token}\r\n"))
            .await?
            .0,
        403
    );
    assert_eq!(
        host.request(path, Some(r#"{"session":"n-a","root":"/"}"#), &headers)
            .await?
            .0,
        422
    );
    let inventory = json!({"type":"inventory","extensions":[],"remotes":[]});
    let (response, sent) = tokio::join!(host.request(path, Some(q), &headers), async {
        let frame = read(&mut ws).await?;
        let cmd = &frame["command"];
        assert_eq!(cmd["adapter"], "workspace-extension");
        assert_eq!(
            cmd["payload"],
            json!({"root":"/worktrees/n-a","operation":{"type":"inventory"}})
        );
        answer(&mut ws, &cmd["request_id"], true, inventory.clone()).await
    });
    sent?;
    let (status, body) = response?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(serde_json::from_str::<Value>(&body)?, inventory);
    let path = "/v1/pulls";
    let mut query = json!({"session":"n-a","resource":{"plugin":"fixture","version":"1","digest":"exact",
       "remote":"origin","view":"pulls","page":2,"item":"7"},"review":{"repository_id":"42"}});
    assert_eq!(
        host.request(path, Some(&query.to_string()), &headers)
            .await?
            .0,
        422
    );
    query["review"]["revision"] = json!("a".repeat(64));
    let question = query.to_string();
    let changed = json!({"type":"unavailable","code":"review_changed"});
    let (response, sent) = tokio::join!(host.request(path, Some(&question), &headers), async {
        let frame = read(&mut ws).await?;
        let cmd = &frame["command"];
        assert_eq!(cmd["adapter"], "workspace-extension");
        assert_eq!(
            cmd["payload"],
            json!({"root":"/worktrees/n-a","operation":{"type":"read",
          "identity":{"pluginId":"fixture","pluginVersion":"1","generationDigest":"exact"},
          "remote":"origin","view":"pulls","page":2,"item":"7","filter":null,
          "review":{"repositoryId":"42","revision":"a".repeat(64)}}})
        );
        answer(&mut ws, &cmd["request_id"], true, changed.clone()).await
    });
    sent?;
    let (status, body) = response?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(serde_json::from_str::<Value>(&body)?, changed);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn project_checks_need_a_person_and_live_worker() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = projects::config(root.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["project_checks"] = json!(["fixture"]);
    fs::write(&cfg, data.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &projects::create("n-a")).await?;
    let work = projects::request(&mut ws, "n-a").await?;
    projects::reply(&mut ws, work, "/worktrees/n-a", true).await?;
    read(&mut ws).await?;
    let path = "/v1/checks/n-a";
    let token = admin(&cfg, "issue", "session", "n-a").await?;
    let agent = format!("Authorization: Bearer {token}\r\n");
    let q = r#"{"operation":"a","check":"lint","epoch":"old"}"#;
    for body in [None, Some(q)] {
        assert_eq!(host.request(path, body, &agent).await?.0, 403);
    }
    assert_eq!(host.request(path, Some(q), &person()).await?.0, 403);
    let altered = r#"{"operation":"a","check":"lint","epoch":"old","argv":["anything"]}"#;
    assert_eq!(host.request(path, Some(altered), &person()).await?.0, 422);
    let headers = person();
    let (res, sent) = tokio::join!(host.request(path, None, &headers), async {
        let id=asked_for(&mut ws,json!({"type":"checks","root":"/worktrees/n-a","session":"n-a","action":{"kind":"list"}})).await?;
        answer(
            &mut ws,
            &id,
            true,
            json!({"epoch":"one","apiVersion":1,"runnable":true,"declared":[],"runs":[]}),
        )
        .await
    });
    sent?;
    let (code, text) = res?;
    assert_eq!(code, 200);
    let page: Value = serde_json::from_str(&text)?;
    assert_eq!(page["allowed"], false);
    assert_eq!(page["runnable"], false);
    Ok(())
}

// The navigator and inspector can both be loading when Review opens a file
// and asks for the checks. Hold the first two replies to force that overlap.
async fn review_burst(checks: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = projects::config(root.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["file_view"] = json!(["fixture"]);
    data["project_checks"] = json!(["fixture"]);
    fs::write(&cfg, data.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &projects::create("n-a")).await?;
    let work = projects::request(&mut ws, "n-a").await?;
    projects::reply(&mut ws, work, "/worktrees/n-a", true).await?;
    read(&mut ws).await?;
    let headers = person();
    let tree = r#"{"session":"n-a","path":"src"}"#;
    let (first, second, third) = tokio::try_join!(
        host.request("/v1/tree", Some(tree), &headers),
        host.request("/v1/tree", Some(tree), &headers),
        async {
            let payload = json!({"type":"tree","root":"/worktrees/n-a","path":"src"});
            let a = asked_for(&mut ws, payload.clone()).await?;
            let b = asked_for(&mut ws, payload).await?;
            let (path, body, ask, reply) = if checks {
                (
                    "/v1/checks/n-a",
                    None,
                    json!({"type":"checks","root":"/worktrees/n-a","session":"n-a","action":{"kind":"list"}}),
                    json!({"epoch":"one","apiVersion":1,"runnable":true,"declared":[],"runs":[]}),
                )
            } else {
                (
                    "/v1/file",
                    Some(r#"{"session":"n-a","path":"src/a.rs"}"#),
                    json!({"type":"file","root":"/worktrees/n-a","path":"src/a.rs","offset":0}),
                    json!({"size":2,"revision":"r","text":"ok"}),
                )
            };
            let request = host.request(path, body, &headers);
            tokio::pin!(request);
            tokio::select! {
                result = &mut request => anyhow::bail!("early {path} response {:?}",result?),
                id = asked_for(&mut ws,ask.clone()) => anyhow::bail!("exceeded session limit: {:?}",id?),
                () = tokio::time::sleep(Duration::from_millis(250)) => {},
            }
            let listed = json!({"entries":[],"truncated":false});
            answer(&mut ws, &a, true, listed.clone()).await?;
            let id = asked_for(&mut ws, ask).await?;
            answer(&mut ws, &id, true, reply).await?;
            answer(&mut ws, &b, true, listed).await?;
            request.await
        }
    )?;
    assert_eq!(first.0, 200);
    assert_eq!(second.0, 200);
    let (code, text) = third;
    assert_eq!(code, 200, "{text}");
    let value: Value = serde_json::from_str(&text)?;
    if checks {
        assert_eq!(value["apiVersion"], 1);
    } else {
        assert_eq!(value["text"], "ok");
    }
    host.stop().await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn checks_wait_for_a_review_read_slot() -> Result<()> {
    review_burst(true).await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn files_wait_for_a_review_read_slot() -> Result<()> {
    review_burst(false).await
}
