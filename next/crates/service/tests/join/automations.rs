use super::*;

const PATH: &str = "/v1/automations";

/// Only a stopped fixture can approve without a recent sign-in. What an
/// approval writes beside the state: model and effort, here of no preset.
fn approved(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    tx.execute(
        "UPDATE automations SET binding=replace(binding,'}',',\"approved\":{}}')
         WHERE instr(binding,'\"approved\"')=0",
        [],
    )?;
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn held_automation_never_creates_a_session() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = projects::config(root.path())?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let list = json!({"action":"list"}).to_string();
    let host = Process::start(&cfg).await?;
    assert_eq!(host.request(PATH, Some(&list), &headers).await?.0, 404);
    host.stop().await?;

    let mut config: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    config["access_modes"] = json!(true);
    config["settings_automations"] = json!(true);
    fs::write(&cfg, config.to_string())?;
    let host = Process::start(&cfg).await?;
    let token = admin(&cfg, "issue", "host", "fixture").await?;
    let bearer = format!("Authorization: Bearer {token}\r\n");
    assert_eq!(host.request(PATH, Some(&list), &bearer).await?.0, 403);
    let stage = json!({"action":"stage","id":"morning","operation":"stage","expected":0,
        "plan":{"account":"fixture","machine":"fixture","title":"Daily",
            "project":"demo","text":"report","every_ms":3600000,"window_ms":0}});
    let mut wrong = stage.clone();
    wrong["plan"]["account"] = json!("missing");
    assert_eq!(
        host.request(PATH, Some(&wrong.to_string()), &headers)
            .await?
            .0,
        409
    );
    for _ in 0..2 {
        let (status, reply) = host
            .request(PATH, Some(&stage.to_string()), &headers)
            .await?;
        assert_eq!(status, 200, "{reply}");
        assert_eq!(
            serde_json::from_str::<Value>(&reply)?["rows"][0]["revision"],
            1
        );
    }
    let challenge =
        json!({"action":"challenge","id":"morning","operation":"activate","expected":1});
    assert_eq!(
        host.request(PATH, Some(&challenge.to_string()), &headers)
            .await?
            .0,
        428
    );
    host.stop().await?;

    // An approved fixture due during downtime. This browser has no issuer
    // approval, so it cannot create that state via the public endpoint.
    let journal = || Journal::open(&root.path().join("ledger"), &root.path().join("witness"));
    journal()?.write_with(|tx| {
        assert_eq!(
            tx.execute(
                "UPDATE automations SET state='active',revision=2,due=? WHERE id='morning'",
                [Time.now().day_ms]
            )?,
            1
        );
        approved(tx)
    })?;
    config["account"]["admitted"] = json!(false);
    fs::write(&cfg, config.to_string())?;
    let host = Process::start(&cfg).await?;
    let show = json!({"action":"show","id":"morning"}).to_string();
    awaited(async {
        loop {
            let (status, body) = host.request(PATH, Some(&show), &headers).await?;
            assert_eq!(status, 200);
            let data: Value = serde_json::from_str(&body)?;
            if data["runs"][0]["state"] == "blocked" {
                return Ok::<_, anyhow::Error>(());
            }
            clock::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    host.stop().await?;
    journal()?.read_with(|tx| {
        assert_eq!(
            tx.query_row("SELECT count(*) FROM service_sessions", [], |r| r
                .get::<_, usize>(0))?,
            0
        );
        Ok(())
    })
}

/// The run ends as refused. Nothing of it was submitted.
#[tasks::test]
#[ignore = "staged Pack"]
async fn no_automation_runs_on_an_account_closed_for_agents() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = projects::config(root.path())?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["access_modes"] = json!(true);
    v["settings_automations"] = json!(true);
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    automation(
        &host,
        json!({"action":"stage","id":"daily","operation":"stage","expected":0,
           "plan":{"account":"fixture","machine":"fixture","title":"Daily","project":"demo",
           "text":"report","every_ms":3600000,"window_ms":0}}),
    )
    .await?;
    host.stop().await?;
    let journal = || Journal::open(&root.path().join("ledger"), &root.path().join("witness"));
    journal()?.write_with(|tx| {
        tx.execute(
            "INSERT INTO service_about_layout VALUES('agent-use
'||'person',1,'','{\"deny\":[\"fixture\"]}')",
            [],
        )?;
        tx.execute(
            "UPDATE automations SET state='active',revision=2,due=?",
            [Time.now().day_ms],
        )?;
        approved(tx)
    })?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let _ws = online(&host, &key, &enc).await?;
    timeout(Duration::from_secs(20), async {
        loop {
            let data = automation(&host, json!({"action":"show","id":"daily"})).await?;
            match data["runs"][0]["state"].as_str() {
                Some("failed") => {
                    assert_eq!(data["runs"][0]["error"], "agent_initiated_use_denied");
                    return Ok(());
                }
                None | Some("queued" | "waiting" | "starting" | "blocked") => {}
                Some(other) => anyhow::bail!("{other}"),
            }
            clock::sleep(Duration::from_millis(50)).await;
        }
    })
    .await??;
    host.stop().await?;
    journal()?.read_with(|tx| {
        let made: usize =
            tx.query_row("SELECT count(*) FROM service_sessions", [], |r| r.get(0))?;
        assert_eq!(made, 0);
        Ok(())
    })?;

    // The release before does not know the choice (see `AGENT_USE_OLD` in
    // control_create.rs). Paused, or with the setting off, it starts none.
    let before = std::env::var_os("AGENT_USE_OLD");
    let old = before.as_deref().map_or(Path::new(BIN), Path::new);
    for (state, offered) in [("paused", true), ("active", false), ("active", true)] {
        journal()?.write_with(|tx| {
            if before.is_none() {
                tx.execute(
                    "DELETE FROM service_about_layout WHERE owner GLOB 'agent-use*'",
                    [],
                )?;
            }
            // Two runs of one automation begin at least a minute apart.
            tx.execute("UPDATE automation_runs SET created=created-120000", [])?;
            tx.execute(
                "UPDATE automations SET state=?,due=?",
                (state, Time.now().day_ms),
            )?;
            Ok(())
        })?;
        v["settings_automations"] = json!(offered);
        fs::write(&cfg, v.to_string())?;
        let host = Process::start_with(&cfg, old).await?;
        let mut ws = online(&host, &key, &enc).await?;
        let held = state == "paused" || !offered;
        // A run first asks the Machine for its checkout.
        let wait = Duration::from_secs(if held { 4 } else { 20 });
        let made = match timeout(wait, ws.next()).await {
            Err(_) => 0,
            Ok(frame) => {
                let frame = frame.context("closed")??;
                let frame: Value = serde_json::from_str(frame.to_text()?)?;
                usize::from(
                    frame["command"]["payload"]["session_id"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("n-auto-")),
                )
            }
        };
        host.stop().await?;
        assert_eq!(made, usize::from(!held), "{state} {offered}");
    }
    Ok(())
}

async fn automation(host: &Process, q: Value) -> Result<Value> {
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, body) = host.request(PATH, Some(&q.to_string()), &headers).await?;
    ensure!(status == 200, "automation status {status}");
    Ok(serde_json::from_str(&body)?)
}

async fn due(
    root: &Path,
    capabilities: bool,
    trusted_build: bool,
) -> Result<(Process, Socket, String, Value)> {
    due_within(root, capabilities, trusted_build, 0).await
}

async fn due_within(
    root: &Path,
    capabilities: bool,
    trusted_build: bool,
    window: u64,
) -> Result<(Process, Socket, String, Value)> {
    let cfg = projects::config(root)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["access_modes"] = json!(true);
    v["settings_automations"] = json!(true);
    v["extension_view"] = json!(["fixture"]);
    let key = root.join("push-key");
    fs::write(&key, [7; 32])?;
    fs::set_permissions(&key, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    v["push"] = json!({"private_key_file":key,"subject":"mailto:test@example.invalid","origins":["https://push.invalid"]});
    if capabilities {
        v["agent_calls"] = json!({"mode":"tasks"});
        for field in [
            "settings_agents",
            "session_tools",
            "session_memory",
            "session_options",
        ] {
            v[field] = json!(true);
        }
        v["memory_home"] = json!("fixture");
    }
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    let mut ask = json!({"action":"stage","id":"daily","operation":"stage","expected":0,
       "plan":{"account":"fixture","machine":"fixture","title":"Daily","project":"demo",
       "text":"report","every_ms":3600000,"window_ms":window}});
    if capabilities {
        ask["plan"]["preset"] = json!("astra-6-3-medium");
    }
    automation(&host, ask).await?;
    host.stop().await?;
    Journal::open(&root.join("ledger"),&root.join("witness"))?.write_with(|tx|{
        if capabilities {
            tx.execute("INSERT OR REPLACE INTO service_agent_defaults VALUES('person','codex',?)",[serde_json::to_vec(&json!({"provider":"codex","revision":1,"memory_tools":true,"memory_recall":true}))?])?;
        }
        tx.execute("UPDATE automations SET state='active',revision=2,due=?",[Time.now().day_ms])?;
        approved(tx)?;
        if capabilities {
            tx.execute("UPDATE automations SET binding=replace(binding,'{}','{\"model\":\"gpt-6.3-astra\",\"effort\":\"medium\"}')",[])?;
        }
        Ok(())
    })?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root).await?;
    let mut ws = if trusted_build {
        trusted::connect(&host, &key, &enc, "0.1.0", &["/", "/source"]).await?
    } else {
        online(&host, &key, &enc).await?
    };
    let frame = read(&mut ws).await?;
    let cmd = &frame["command"];
    let session = cmd["payload"]["session_id"]
        .as_str()
        .context("missing checkout")?
        .to_owned();
    ensure!(session.starts_with("n-auto-"));
    Ok((host, ws, session, cmd["request_id"].clone()))
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn no_call_gateway_for_a_scheduled_worker() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, s, id) = due(root.path(), true, false).await?;
    projects::reply(&mut ws, id, &format!("/worktrees/{s}"), true).await?;
    let frame = read(&mut ws).await?;
    assert!(
        frame["command"]["request"]["action"]["grant"].is_null(),
        "automation got a call grant"
    );
    assert_eq!(frame["frame"]["command"]["command"], "ensure_session");
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn automation_launch_has_no_memory_or_extensions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, s, id) = due(root.path(), true, false).await?;
    projects::reply(&mut ws, id, &format!("/worktrees/{s}"), true).await?;
    let mut frame = read(&mut ws).await?;
    if frame["command"]["command"] == "execution" {
        ws.send(Message::Text(json!({"type":"event","event":{"event":"execution_response","request_id":frame["command"]["request_id"],"response":{"kind":"call_gateway"}}}).to_string().into())).await?;
        frame = read(&mut ws).await?;
    }
    let start = &frame["frame"]["command"];
    assert_eq!(start["command"], "ensure_session");
    assert!(
        start["session"]["extensions"].is_null(),
        "inherited personal memory"
    );
    let options = &start["session"]["initial_config_preferences"];
    assert_eq!(options["model"], "gpt-6.3-astra", "{start}");
    assert_eq!(options["reasoning_effort"], "medium", "{start}");
    // A mode-aware worker must confirm read-only before it can receive text.
    let mut known = start.clone();
    // A Machine keeps the launch without them.
    known["session"]
        .as_object_mut()
        .context("no launch")?
        .remove("initial_config_preferences");
    let mut worker = snapshot(&known);
    worker["generation"] = start["session"]["generation"].clone();
    send(&mut ws, json!({"type":"snapshot","worker":worker})).await?;
    let event = |seq: u64, body: Value| json!({"type":"worker_event","session_id":s,"worker_epoch":"w","runtime_seq":seq,"event":body});
    let mode = |current: &str| json!({"event":"config_options","options":[{"id":"mode","currentValue":current,"options":[{"value":"read-only","name":"read-only"},{"value":"agent-full-access","name":"agent-full-access"}]},{"id":"model","currentValue":"gpt-6.3-astra"},{"id":"reasoning_effort","currentValue":"medium"}]});
    send(&mut ws, event(1, mode("agent-full-access"))).await?;
    send(
        &mut ws,
        event(2, json!({"event":"status","state":"running"})),
    )
    .await?;
    let change = workers::next(&mut ws, "set_config_option").await?;
    assert_eq!(change["value"], "read-only");
    send(&mut ws, event(3, mode("read-only"))).await?;
    let prompt = workers::next(&mut ws, "prompt").await?;
    assert_eq!(prompt["content"][0]["text"], "report");
    host.stop().await
}

/// Nobody can choose another model for a run. One that the worker refuses, or
/// never answers, ends the run as failed, which counts for the pause after
/// repeated failures. Nothing is sent, and the worker is released.
#[tasks::test]
#[ignore = "staged Pack"]
async fn a_model_that_the_worker_does_not_take_fails_the_run() -> Result<()> {
    for (answer, window, wait) in [(true, 0, 5), (false, 0, 65), (false, 7_200_000, 305)] {
        let root = tempfile::tempdir()?;
        let (host, mut ws, s, id) = due_within(root.path(), true, false, window).await?;
        projects::reply(&mut ws, id, &format!("/worktrees/{s}"), true).await?;
        let mut frame = read(&mut ws).await?;
        if frame["command"]["command"] == "execution" {
            ws.send(Message::Text(json!({"type":"event","event":{"event":"execution_response","request_id":frame["command"]["request_id"],"response":{"kind":"call_gateway"}}}).to_string().into())).await?;
            frame = read(&mut ws).await?;
        }
        let mut start = frame["frame"]["command"].clone();
        // A Machine keeps the launch without them.
        start["session"]
            .as_object_mut()
            .context("no launch")?
            .remove("initial_config_preferences");
        let mut worker = snapshot(&start);
        worker["generation"] = start["session"]["generation"].clone();
        send(&mut ws, json!({"type":"snapshot","worker":worker})).await?;
        let event = |seq: u64, body: Value| json!({"type":"worker_event","session_id":s,"worker_epoch":"w","runtime_seq":seq,"event":body});
        send(&mut ws, event(1, json!({"event":"config_options","options":[{"id":"mode","currentValue":"read-only","options":[{"value":"read-only","name":"read-only"}]},{"id":"model","currentValue":"other"},{"id":"reasoning_effort","currentValue":"medium"}]}))).await?;
        send(
            &mut ws,
            event(2, json!({"event":"status","state":"running"})),
        )
        .await?;
        let change = workers::next(&mut ws, "set_config_option").await?;
        assert_eq!(change["value"], "gpt-6.3-astra");
        if answer {
            let refusal = json!({"event":"error","message":"set model: not available"});
            send(&mut ws, event(3, refusal)).await?;
        }
        let mut released = false;
        for _ in 0..wait {
            let beat = json!({"type":"heartbeat","sent_at_ms":1}).to_string();
            ws.send(Message::Text(beat.into())).await?;
            for sent in waits::idle_recovery::frames(&mut ws, 1000).await? {
                assert_ne!(sent["command"], "prompt");
                released |= sent["command"] == "hibernate_session";
            }
        }
        host.stop().await?;
        let state: String =
            Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?.read_with(
                |tx| Ok(tx.query_row("SELECT state FROM automation_runs", [], |r| r.get(0))?),
            )?;
        assert_eq!(
            (state.as_str(), released),
            ("failed", true),
            "{answer} {window}"
        );
    }
    Ok(())
}

/// The approval holds the model and the effort. A release that gives the
/// preset another meaning does not start the plan, and says so.
#[tasks::test]
#[ignore = "staged Pack"]
async fn a_preset_with_another_meaning_waits_for_a_new_approval() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, ws, ..) = due(root.path(), true, false).await?;
    drop(ws);
    host.stop().await?;
    activate(root.path())?;
    Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?.write_with(|tx| {
        tx.execute("UPDATE automation_runs SET state='completed'", [])?;
        let changed = tx.execute(
            "UPDATE automations SET binding=replace(binding,'\"effort\":\"medium\"','\"effort\":\"low\"')",
            [],
        )?;
        assert_eq!(changed, 1);
        Ok(())
    })?;
    let host = Process::start(&root.path().join("settings.json")).await?;
    let shown = until(&host, "blocked").await?;
    assert_eq!(shown["rows"][0]["state"], "paused");
    assert_eq!(shown["runs_with"], "gpt-6.3-astra, medium effort");
    assert_eq!(
        shown["paused_why"],
        "Its preset astra-6-3-medium now means gpt-6.3-astra, medium effort. It was approved with gpt-6.3-astra, low effort."
    );
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn no_extension_discovery_for_a_run() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, s, id) = due(root.path(), false, false).await?;
    projects::reply(&mut ws, id, &format!("/worktrees/{s}"), true).await?;
    workers::next(&mut ws, "ensure_session").await?;
    let page = api_reading(&host, &json!({"tag":"history","session":s}), "extensions").await?;
    assert!(page["summary"]["extensions"].is_null());
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    assert_eq!(
        host.request(
            "/v1/extensions",
            Some(&json!({"session":s}).to_string()),
            &headers
        )
        .await?
        .0,
        409
    );
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn a_run_never_accepts_an_extra_person_prompt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, _ws, s, _) = due(root.path(), false, false).await?;
    assert!(
        api(
            &host,
            &json!({"tag":"prompt","session":s,"operation":"extra","text":"extra"})
        )
        .await
        .is_err()
    );
    host.stop().await
}

/// How many notices the runs caused, whoever listens.
fn notices(root: &Path) -> Result<usize> {
    Journal::open(&root.join("ledger"), &root.join("witness"))?
        .read_with(|tx| Ok(tx.query_row("SELECT count(*) FROM push_seen", [], |r| r.get(0))?))
}

async fn failed_run(cause: &str, expected: &str) -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, s, id) = due(root.path(), false, cause == "refused").await?;
    if cause == "checkout" {
        projects::reply(&mut ws, id, "/source", false).await?;
    } else {
        projects::reply(&mut ws, id, &format!("/worktrees/{s}"), true).await?;
        let start = workers::next(&mut ws, "ensure_session").await?;
        if cause == "disconnect" {
            drop(ws);
        } else {
            assert_eq!(start["session"]["cwd"], format!("/worktrees/{s}"));
            send(&mut ws,json!({"type":"command_ack","command_id":format!("ensure:{s}"),"session_id":s,"accepted":false,"reason":format!("session workspace is outside this Machine's trusted roots: /worktrees/{s}")})).await?;
        }
    }
    let mut state = Value::Null;
    for _ in 0..80 {
        let result = automation(&host, json!({"action":"show","id":"daily"})).await?;
        assert_eq!(result["runs"].as_array().unwrap().len(), 1);
        state = result["runs"][0]["state"].clone();
        if state == expected {
            break;
        }
        clock::sleep(Duration::from_millis(50)).await;
    }
    let page = api(&host, &json!({"tag":"history","session":s})).await?;
    assert_eq!(
        state, expected,
        "{cause} start {}",
        page["summary"]["start"]
    );
    host.stop().await?;
    assert_eq!(notices(root.path())?, 1, "{cause}");
    Ok(())
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn checkout_failure_finishes_run() -> Result<()> {
    failed_run("checkout", "failed").await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn launch_refusal_finishes_run() -> Result<()> {
    failed_run("refused", "failed").await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn disconnect_finishes_uncertain_launch() -> Result<()> {
    failed_run("disconnect", "unknown").await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn unverified_refusal_finishes_as_unknown() -> Result<()> {
    failed_run("unverified", "unknown").await
}

async fn state_of(host: &Process) -> Result<Value> {
    automation(host, json!({"action":"show","id":"daily"})).await
}
async fn until(host: &Process, want: &str) -> Result<Value> {
    let mut last = Value::Null;
    for () in asking() {
        last = state_of(host).await?;
        if last["runs"][0]["state"] == want {
            return Ok(last);
        }
        clock::sleep(Duration::from_millis(50)).await;
    }
    anyhow::bail!("never {want}: {last}")
}
async fn offline(root: &Path) -> Result<(PathBuf, Process)> {
    let cfg = projects::config(root)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["access_modes"] = json!(true);
    v["settings_automations"] = json!(true);
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    automation(
        &host,
        json!({"action":"stage","id":"daily","operation":"stage","expected":0,
       "plan":{"account":"fixture","machine":"fixture","title":"Daily","project":"demo",
       "text":"report","every_ms":3600000,"window_ms":0}}),
    )
    .await?;
    host.stop().await?;
    activate(root)?;
    let host = Process::start(&cfg).await?;
    // "starting" is durable before intake. Stop only once the creation
    // transaction exists, otherwise this would exercise lost intake.
    let row = until(&host, "starting").await?;
    let history = json!({"tag":"history","session":row["runs"][0]["session"]});
    awaited(async {
        while api(&host, &history).await.is_err() {
            clock::sleep(Duration::from_millis(30)).await;
        }
    })
    .await;
    Ok((cfg, host))
}
fn activate(root: &Path) -> Result<()> {
    Journal::open(&root.join("ledger"), &root.join("witness"))?.write_with(|tx| {
        tx.execute(
            "UPDATE automations SET state='active',revision=revision+(state!='active'),due=?",
            [Time.now().day_ms],
        )?;
        // Only the one-minute spacing: pretend that the first slot is an hour old.
        tx.execute(
            "UPDATE automation_runs SET created=created-3600000,due=due-3600000",
            [],
        )?;
        approved(tx)
    })
}

async fn boot(ws: &mut Socket, s: &str, start: &Value) -> Result<()> {
    let mut worker = snapshot(start);
    worker["generation"] = start["session"]["generation"].clone();
    send(ws, json!({"type":"snapshot","worker":worker})).await?;
    let ev = |seq: u64, body: Value| json!({"type":"worker_event","session_id":s,"worker_epoch":"w","runtime_seq":seq,"event":body});
    send(ws, ev(1, json!({"event":"config_options","options":[{"id":"mode","currentValue":"read-only","options":[{"value":"read-only","name":"read-only"}]}]}))).await?;
    send(ws, ev(2, json!({"event":"status","state":"running"}))).await
}

async fn next_slot(root: &Path, previous: &str, final_state: &str) -> Result<()> {
    activate(root)?;
    let host = Process::start(&root.join("settings.json")).await?;
    let state = until(&host, "starting").await?;
    let runs = state["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    assert_ne!(runs[0]["session"], previous);
    assert_eq!(runs[1]["session"], previous);
    assert_eq!(runs[1]["state"], final_state);
    host.stop().await
}

async fn pause(host: &Process) -> Result<()> {
    automation(
        host,
        json!({"action":"pause","id":"daily","operation":"p","expected":2}),
    )
    .await?;
    Ok(())
}
async fn replace(host: &Process, revision: u64) -> Result<()> {
    automation(
        host,
        json!({"action":"stage","id":"daily","operation":"replacement","expected":revision,
        "plan":{"account":"fixture","machine":"fixture","title":"Daily","project":"demo",
        "text":"corrected","every_ms":3600000,"window_ms":0}}),
    )
    .await?;
    Ok(())
}

async fn offline_change(change: &str, expected: &str) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (cfg, host) = offline(root).await?;
    let state = state_of(&host).await?;
    let s = state["runs"][0]["session"].as_str().unwrap();
    match change {
        "pause" => pause(&host).await?,
        "replace" => {
            pause(&host).await?;
            replace(&host, 3).await?;
        }
        "revision" => replace(&host, 2).await?,
        _ => {}
    }
    host.stop().await?;
    let db = Journal::open(&root.join("ledger"), &root.join("witness"))?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    match change {
        "source" => v["projects"][0]["source_path"] = json!("/moved"),
        "package" => {
            let dir = root.join("provider");
            let manifest = dir.join("manifest.json");
            let mut m: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
            m["settings_schema"] = json!("{ }");
            fs::write(manifest, m.to_string())?;
            let digest = Directory::read(&dir)?.digest().to_owned();
            assert_ne!(v["plugins"][1]["digest"], digest);
            v["plugins"][1]["digest"] = json!(digest);
            v["provider_kinds"] = json!({(digest):"codex"});
        }
        "signin" => {
            // Install a second synthetic receipt directly, with no login flow.
            db.write_with(|tx| {
                assert_eq!(
                    tx.execute(
                        "UPDATE native_logins SET generation=2 WHERE scope='fixture'",
                        []
                    )?,
                    1
                );
                Ok(())
            })?;
            let auth = Authority::new(db.clone(), Time);
            auth.open("fixture", policy(), &[], None).unwrap();
            auth.logged_in(
                "fixture",
                Login {
                    machine: "fixture".into(),
                    generation: 2,
                },
            )
            .unwrap();
            auth.close().unwrap();
        }
        "archive" | "late" | "revision" => db.write_with(|tx| {
            match change {
                "archive" => tx.execute(
                    "UPDATE automations SET state='archived',revision=revision+1,due=NULL",
                    [],
                )?,
                "revision" => tx.execute(
                    "UPDATE automations SET state='active',revision=revision+1",
                    [],
                )?,
                _ => tx.execute("UPDATE automation_runs SET due=due-61000", [])?,
            };
            Ok(())
        })?,
        _ => {}
    }
    drop(db);
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root).await?;
    let mut ws = online(&host, &key, &enc).await?;
    if let Ok(frame) = timeout(Duration::from_millis(600), read(&mut ws)).await {
        let f = frame?;
        assert_eq!(f["command"]["payload"]["session_id"], s);
        projects::reply(
            &mut ws,
            f["command"]["request_id"].clone(),
            &format!("/worktrees/{s}"),
            true,
        )
        .await?;
    }
    assert!(
        timeout(Duration::from_millis(1300), read(&mut ws))
            .await
            .is_err(),
        "obsolete run reached Machine"
    );
    until(&host, expected).await?;
    if expected == "blocked" {
        replace(&host, 2).await?;
    }
    drop(ws);
    host.stop().await?;
    if expected != "cancelled" {
        next_slot(root, s, expected).await?;
    }
    Ok(())
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn offline_pause_prevents_start() -> Result<()> {
    offline_change("pause", "cancelled").await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn offline_replace_prevents_start() -> Result<()> {
    offline_change("replace", "cancelled").await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn offline_revision_prevents_start() -> Result<()> {
    offline_change("revision", "cancelled").await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn offline_archive_prevents_start() -> Result<()> {
    offline_change("archive", "cancelled").await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn offline_late_prevents_start() -> Result<()> {
    offline_change("late", "skipped").await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn offline_package_prevents_start() -> Result<()> {
    offline_change("package", "blocked").await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn offline_signin_prevents_start() -> Result<()> {
    offline_change("signin", "blocked").await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn offline_source_prevents_start() -> Result<()> {
    offline_change("source", "blocked").await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn pause_after_start_before_prompt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (host, mut ws, s, id) = due(dir.path(), false, false).await?;
    projects::reply(&mut ws, id, &format!("/worktrees/{s}"), true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    pause(&host).await?;
    boot(&mut ws, &s, &start).await?;
    let end = workers::next(&mut ws, "hibernate_session").await?;
    assert_eq!(end["session_id"], s);
    assert!(
        timeout(
            Duration::from_millis(1300),
            workers::next(&mut ws, "prompt")
        )
        .await
        .is_err()
    );
    until(&host, "cancelled").await?;
    host.stop().await
}
/// Another session of the account meets its usage limit while the worker of a run starts.
#[tasks::test]
#[ignore = "staged Pack"]
async fn hold_after_start_never_replays_after_release() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, s, id) = due(root.path(), false, false).await?;
    projects::reply(&mut ws, id, &format!("/worktrees/{s}"), true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    api(&host, &projects::create("n-a")).await?;
    let id = projects::request(&mut ws, "n-a").await?;
    projects::reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let other = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &other, "w").await?;
    let id = &prompt["command_id"];
    event(
        &mut ws,
        2,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    event(&mut ws, 3, json!({"event":"turn_ended","turn_id":id,"stop_reason":r#"error: Internal error: {"codexErrorInfo":"usageLimitExceeded"}"#})).await?;
    let holds = wait_holds(&host).await?;

    boot(&mut ws, &s, &start).await?;
    until(&host, "blocked").await?;
    for h in &holds {
        account_request(
            &host,
            json!({"tag":"release","id":h["id"],"reason":h["reason"]}),
        )
        .await?;
    }
    let end = workers::next(&mut ws, "hibernate_session").await?;
    assert_eq!(end["session_id"], s);
    assert!(
        timeout(
            Duration::from_millis(1500),
            workers::next(&mut ws, "prompt")
        )
        .await
        .is_err()
    );
    until(&host, "blocked").await?;
    drop(ws);
    host.stop().await?;
    next_slot(root.path(), &s, "blocked").await
}
/// The service dies with the prompt on the wire, then the worker is gone for good.
#[tasks::test]
#[ignore = "staged Pack"]
async fn unknown_prompt_releases_only_after_exit() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut host, mut ws, s, id) = due(root.path(), false, false).await?;
    projects::reply(&mut ws, id, &format!("/worktrees/{s}"), true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    boot(&mut ws, &s, &start).await?;
    let prompt = workers::next(&mut ws, "prompt").await?;
    assert_eq!(prompt["content"][0]["text"], "report");
    pause(&host).await?;
    host.child.kill().await?;
    drop(ws);
    let cfg = root.path().join("settings.json");
    let host = Process::start(&cfg).await?;
    let key = root.path().join("key");
    let enc = STANDARD.encode([1; 32]);
    let mut worker = snapshot(&start);
    worker["generation"] = start["session"]["generation"].clone();
    worker["last_runtime_seq"] = json!(2);
    let mut ws = workers::inventory(&host, &key, &enc, worker.clone()).await?;

    until(&host, "unknown").await?;
    assert!(
        timeout(
            Duration::from_millis(1200),
            workers::next(&mut ws, "prompt")
        )
        .await
        .is_err()
    );
    worker["state"] = json!("exited");
    worker["last_runtime_seq"] = json!(3);
    send(&mut ws, json!({"type":"worker_event","session_id":s,"worker_epoch":"w","runtime_seq":3,"event":{"event":"status","state":"exited"}})).await?;
    send(&mut ws, json!({"type":"snapshot","worker":worker})).await?;

    until(&host, "ended").await?;
    assert!(
        timeout(
            Duration::from_millis(1200),
            workers::next(&mut ws, "prompt")
        )
        .await
        .is_err()
    );
    drop(ws);
    host.stop().await?;
    next_slot(root.path(), &s, "ended").await
}
/// The old Matrix accepts only `EndTurn` as a run that worked.
#[tasks::test]
#[ignore = "staged Pack"]
async fn a_turn_that_ends_with_an_error_is_a_failed_run() -> Result<()> {
    for (reason, want) in [
        ("error: Internal error: {}", "failed"),
        ("MaxTokens", "failed"),
        ("EndTurn", "completed"),
    ] {
        let root = tempfile::tempdir()?;
        let (host, mut ws, s, id) = due(root.path(), false, false).await?;
        projects::reply(&mut ws, id, &format!("/worktrees/{s}"), true).await?;
        let start = workers::next(&mut ws, "ensure_session").await?;
        boot(&mut ws, &s, &start).await?;
        let prompt = workers::next(&mut ws, "prompt").await?;
        let turn = prompt["command_id"].clone();
        let ev = |seq: u64, body: Value| json!({"type":"worker_event","session_id":s,"worker_epoch":"w","runtime_seq":seq,"event":body});
        send(
            &mut ws,
            ev(
                3,
                json!({"event":"turn_started","command_id":turn,"turn_id":turn}),
            ),
        )
        .await?;
        send(&mut ws, ev(4, json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"half"}}}))).await?;
        send(
            &mut ws,
            ev(
                5,
                json!({"event":"turn_ended","turn_id":turn,"stop_reason":reason}),
            ),
        )
        .await?;
        until(&host, want).await?;
        host.stop().await?;
        assert_eq!(notices(root.path())?, 1, "{reason}");
    }
    Ok(())
}
/// Several definitions become due in one tick.
#[tasks::test]
#[ignore = "staged Pack"]
async fn several_definitions_share_account_limit() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = projects::config(root.path())?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["access_modes"] = json!(true);
    v["settings_automations"] = json!(true);
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    for id in ["daily", "b", "c"] {
        automation(&host, json!({"action":"stage","id":id,"operation":format!("s-{id}"),"expected":0,
           "plan":{"account":"fixture","machine":"fixture","title":id,"project":"demo","text":format!("report {id}"),"every_ms":300000,"window_ms":0}})).await?;
    }
    host.stop().await?;
    activate(root.path())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let mut sent = vec![];
    // Both reports, and then nothing more for three seconds.
    loop {
        let f = if sent.len() < 2 {
            read(&mut ws).await?
        } else if let Ok(f) = timeout(Duration::from_secs(3), read(&mut ws)).await {
            f?
        } else {
            break;
        };
        let c = &f["command"];
        if c["command"] == "adapter_request" {
            let s = c["payload"]["session_id"].as_str().unwrap().to_owned();
            projects::reply(
                &mut ws,
                c["request_id"].clone(),
                &format!("/worktrees/{s}"),
                true,
            )
            .await?;
        } else if f["frame"]["command"]["command"] == "ensure_session" {
            let start = f["frame"]["command"].clone();
            let s = start["session"]["session_id"].as_str().unwrap().to_owned();
            boot(&mut ws, &s, &start).await?;
        } else if f["frame"]["command"]["command"] == "prompt" {
            sent.push(f["frame"]["command"]["content"][0]["text"].clone());
        }
    }

    assert_eq!(sent.len(), 2);
    assert_ne!(sent[0], sent[1]);
    for id in ["daily", "b", "c"] {
        let r = automation(&host, json!({"action":"show","id":id})).await?;
        assert_eq!(r["runs"].as_array().unwrap().len(), 1);
    }
    host.stop().await
}

#[path = "automation_workers.rs"]
mod capacity;
