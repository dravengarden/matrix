use super::*;

#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn picture_isolation_disabled_while_queued() -> Result<()> {
    picture(false, false).await
}

#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn picture_isolation_finished_prompt() -> Result<()> {
    picture(true, false).await
}

#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn picture_isolation_access_mode() -> Result<()> {
    picture(true, true).await
}

// Refusing this child must not close the socket or send a second prompt.
async fn stays_online(ws: &mut Socket) -> Result<()> {
    let until = clock::Instant::now() + Duration::from_secs(2);
    while let Ok(frame) = clock::timeout_at(until, read_any(ws)).await {
        let frame = frame?;
        let cmd = &frame["frame"]["command"];
        assert_ne!(cmd["session"]["session_id"], "n-a");
        assert_ne!(cmd["session_id"], "n-a");
    }
    Ok(())
}

async fn picture(allowed: bool, mode: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = prepare(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let digest = cfg["account"]["provider_generation_digest"].clone();
    cfg["access_modes"] = json!(true);
    if allowed {
        cfg["image_generations"] = json!([digest]);
    }
    fs::write(&path, cfg.to_string())?;
    let mut host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    for s in ["n-a", "n-p"] {
        api(&host, &json!({"tag":"create","session":s,"operation":"one","provider":"codex","first":"paint"})).await?;
    }
    host.child.kill().await?;
    let ledger = root.path().join("ledger/ledger.sqlite");
    {
        let db = rusqlite::Connection::open(&ledger)?;
        let pin = json!({"binding":{"schema":1,"phase":"managed_child","session_id":"n-a","parent_session_id":"n-p","machine_id":"fixture","workspace_id":"demo","cwd":"/managed/n-a/workspace","profile":"image_v1"},"generation":digest,"account":"fixture"});
        db.execute("INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms) VALUES('c','n-p','op','silent:image_generate:d','task','fixture','n-a','one','t',1)", [])?;
        db.execute(
            "INSERT INTO agent_image_rounds(call,binding) VALUES('c',?)",
            [serde_json::to_vec(&pin)?],
        )?;
        db.execute("DELETE FROM link_views WHERE session='n-a'", [])?;
        db.execute("INSERT INTO service_modes(session,name,desired,revision) VALUES('n-a','mode','\"read-only\"',1)", [])?;
    }
    host = Process::start(&path).await?;
    let mut ws = online(&host, &key, &enc).await?;
    if !allowed {
        stays_online(&mut ws).await?;
        api(&host, &json!({"tag":"list"})).await?;
        return Ok(());
    }
    let start = loop {
        let v = read(&mut ws).await?;
        if v["frame"]["command"]["command"] == "ensure_session"
            && v["frame"]["command"]["session"]["session_id"] == "n-a"
        {
            break v["frame"]["command"].clone();
        }
        if v["frame"]["command"]["command"] == "ensure_session" {
            let c = v["frame"]["command"].clone();
            let mut w = snapshot(&c);
            w["worker_epoch"] = json!("wp");
            send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
            send(&mut ws, json!({"type":"worker_event","session_id":"n-p","worker_epoch":"wp","runtime_seq":1,"event":{"event":"ready"}})).await?;
        }
        if v["frame"]["command"]["command"] == "prompt"
            && v["frame"]["command"]["session_id"] == "n-p"
        {
            let id = v["frame"]["command"]["command_id"].clone();
            send(&mut ws, json!({"type":"worker_event","session_id":"n-p","worker_epoch":"wp","runtime_seq":2,"event":{"event":"turn_started","turn_id":id,"command_id":id}})).await?;
            send(&mut ws, json!({"type":"worker_event","session_id":"n-p","worker_epoch":"wp","runtime_seq":3,"event":{"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}})).await?;
        }
    };
    assert_eq!(start["session"]["execution_binding"]["profile"], "image_v1");
    send(
        &mut ws,
        json!({"type":"snapshot","worker":snapshot(&start)}),
    )
    .await?;
    event(&mut ws, 1, json!({"event":"ready"})).await?;
    let prompt = loop {
        let v = read(&mut ws).await?;
        if v["frame"]["command"]["command"] == "prompt" {
            break v["frame"]["command"].clone();
        }
    };
    let id = &prompt["command_id"];
    event(
        &mut ws,
        2,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
    .await?;
    event(
        &mut ws,
        3,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    let state = || -> Result<String> {
        Ok(rusqlite::Connection::open(&ledger)?.query_row(
            "SELECT state FROM agent_calls",
            [],
            |r| r.get(0),
        )?)
    };
    awaited(async {
        while state()? != "finished" {
            clock::sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
    if mode {
        event(&mut ws, 4, json!({"event":"config_options","options":[{"id":"mode","currentValue":"read-only","options":[{"value":"read-only","name":"r"},{"value":"agent","name":"a"}]}]})).await?;
        let answer = api(&host,&json!({"tag":"set_option","session":"n-a","option":"mode","operation":"wide","value":"agent"})).await;
        // Also simulate the incompatible choice left by the old writer.
        let db = rusqlite::Connection::open(&ledger)?;
        db.execute(
            "UPDATE service_modes SET desired=? WHERE session='n-a'",
            [json!("agent").to_string()],
        )?;
        let list = api(&host, &json!({"tag":"list"})).await?;
        let rows = list["sessions"].as_array().unwrap();
        for id in ["n-a", "n-p"] {
            assert!(rows.iter().any(|row| row["session"] == id));
        }
        let child = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
        let issue = &child["summary"]["issue"];
        assert_eq!(issue["input_id"], "options");
        assert!(issue["reason"].as_str().unwrap().contains("read-only"));
        assert!(answer.unwrap_err().to_string().contains("read-only"));
    } else {
        let answer = api(
            &host,
            &json!({"tag":"prompt","session":"n-a","operation":"two","text":"again"}),
        )
        .await;
        stays_online(&mut ws).await?;
        assert!(answer.unwrap_err().to_string().contains("picture"));
    }
    Ok(())
}

/// After a return from a later release, a worker can still run whose profile only
/// that release starts. The report of its Machine names it beside all others.
#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn a_reading_worker_of_a_later_release_is_reported_and_gets_nothing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = prepare(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["image_generations"] = json!([cfg["account"]["provider_generation_digest"]]);
    fs::write(&path, cfg.to_string())?;
    let mut host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    for s in ["n-a", "n-p"] {
        api(
            &host,
            &json!({"tag":"create","session":s,"operation":"one","provider":"codex","first":"one"}),
        )
        .await?;
    }
    let mut ws = online(&host, &key, &enc).await?;
    let mut workers = std::collections::BTreeMap::new();
    let mut ended = 0;
    while ended < 2 {
        let v = read(&mut ws).await?;
        let cmd = &v["frame"]["command"];
        let event = |s: &Value, seq: u64, event: Value| json!({"type":"worker_event","session_id":s,"worker_epoch":format!("w-{}", s.as_str().unwrap()),"runtime_seq":seq,"event":event});
        if cmd["command"] == "ensure_session" {
            let s = &cmd["session"]["session_id"];
            let mut w = snapshot(cmd);
            w["worker_epoch"] = json!(format!("w-{}", s.as_str().context("session")?));
            send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
            send(&mut ws, event(s, 1, json!({"event":"ready"}))).await?;
            w["last_runtime_seq"] = json!(3);
            workers.insert(s.as_str().context("session")?.to_owned(), w);
        } else if cmd["command"] == "prompt" {
            let (s, id) = (&cmd["session_id"], &cmd["command_id"]);
            send(
                &mut ws,
                event(
                    s,
                    2,
                    json!({"event":"turn_started","turn_id":id,"command_id":id}),
                ),
            )
            .await?;
            send(
                &mut ws,
                event(
                    s,
                    3,
                    json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
                ),
            )
            .await?;
            ended += 1;
        }
    }
    for s in ["n-a", "n-p"] {
        let ask = json!({"tag":"history","session":s});
        awaited(async {
            while api(&host, &ask).await?["summary"]["last"] != 3 {
                clock::sleep(Duration::from_millis(20)).await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await?;
    }
    drop(ws);
    host.child.kill().await?;

    // What the later release leaves: an open call, and its child in the words
    // that this release reads.
    let cwd = "/managed/n-a/workspace";
    let mut child = json!({"schema":1,"phase":"managed_child","session_id":"n-a","parent_session_id":"n-p","machine_id":"fixture","workspace_id":"demo","cwd":cwd,"profile":"image_v1"});
    let pin = json!({"binding":child,"generation":"","account":"fixture"});
    child["schema"] = json!(2);
    let db = rusqlite::Connection::open(root.path().join("ledger/ledger.sqlite"))?;
    db.execute("INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms) VALUES('c','n-p','op','silent:review:d','review','fixture','n-a','two','t',1)", [])?;
    db.execute(
        "INSERT INTO agent_image_rounds(call,binding) VALUES('c',?)",
        [serde_json::to_vec(&pin)?],
    )?;
    db.execute(
        "UPDATE link_views SET body=CAST(json_set(CAST(body AS TEXT),'$.binding.launch.cwd',?1,
         '$.binding.launch.execution_binding',json(?2)) AS BLOB) WHERE session='n-a'",
        (cwd, child.to_string()),
    )?;
    drop(db);
    child["schema"] = json!(1);
    child["profile"] = json!("read_only_v1");
    let reading = &mut workers.get_mut("n-a").context("child")?["launch"];
    reading["cwd"] = json!(cwd);
    reading["execution_binding"] = child;

    host = Process::start(&path).await?;
    let mut ws =
        waits::idle_recovery::line(&host, &key, &enc, workers.into_values().collect()).await?;
    // It may refuse the first of them, and never sends it.
    let _ = api(
        &host,
        &json!({"tag":"prompt","session":"n-a","operation":"two","text":"to the child"}),
    )
    .await;
    api(
        &host,
        &json!({"tag":"prompt","session":"n-p","operation":"two","text":"to the caller"}),
    )
    .await?;
    let mut told = Vec::new();
    let heard = clock::timeout(Duration::from_secs(20), async {
        loop {
            let cmd = read_any(&mut ws).await?["frame"]["command"].take();
            let named = [&cmd["session_id"], &cmd["session"]["session_id"]];
            ensure!(!named.iter().any(|s| **s == "n-a"), "{cmd}");
            if cmd["command"] == "prompt" {
                told.push(cmd["session_id"].clone());
            }
        }
    });
    if let Ok(broken) = heard.await {
        let never: Result<()> = broken;
        return never;
    }
    assert_eq!(told, ["n-p"]);
    host.stop().await
}
