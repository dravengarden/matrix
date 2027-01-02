// Real host and Journal, synthetic Machine and account.
use super::*;

pub(super) async fn control(ws: &mut Socket) -> Result<Value> {
    loop {
        let text = awaited(ws.next()).await.context("closed")??;
        let v: Value = serde_json::from_str(text.to_text()?)?;
        ensure!(
            v["frame"]["type"] != "core_command",
            "unexpected worker command"
        );
        if v["command"]["command"] == "adapter_request"
            || v["command"]["request"]["action"]["kind"] == "prepare_managed_round"
        {
            continue;
        }
        if v["type"] == "command" {
            return Ok(v["command"].clone());
        }
    }
}
pub(in super::super) async fn ask(ws: &mut Socket, g: &Value, action: Value) -> Result<Value> {
    let frame = json!({"type":"event","event":{"event":"managed_call","request_id":"ask","grant":g,"action":action}});
    ws.send(Message::Text(frame.to_string().into())).await?;
    let cmd = control(ws).await?;
    ensure!(
        cmd["command"] == "managed_call_reply" && cmd["request_id"] == "ask",
        "missing correlated reply"
    );
    Ok(cmd["response"].clone())
}
pub(in super::super) fn invoke(name: &str, args: Value) -> Value {
    json!({"kind":"agent_invoke","action":name,"arguments":args,"operation":"op"})
}
async fn help(ws: &mut Socket, g: &Value, topic: &str) -> Result<Value> {
    let code = format!("return await cowboy.api.help({});", json!(topic));
    ask(
        ws,
        g,
        json!({"kind":"agent_read","language":"js","code":code}),
    )
    .await
}
fn task() -> Value {
    json!({"provider":"codex","title":"test","purpose":"task","text":"work"})
}
async fn parent(root: &Path, mode: &str) -> Result<(Process, Socket, Value)> {
    let (host, ws, g, ..) = setup(root, mode).await?;
    Ok((host, ws, g))
}
type Setup = (
    Process,
    Socket,
    Value,
    PathBuf,
    PathBuf,
    String,
    Value,
    Value,
);
async fn setup(root: &Path, mode: &str) -> Result<Setup> {
    setup_with(root, mode, false, false).await
}
async fn setup_with(root: &Path, mode: &str, stopping: bool, fork: bool) -> Result<Setup> {
    let cfg = config(root)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["agent_calls"] = json!({"mode":mode});
    v["agent_widgets"] = json!(true);
    if fork {
        v["fork"] = json!(true);
        v["fork_target"] = json!(true);
    }
    if stopping {
        v["trash"] = json!(true);
        v["project_checks"] = json!(["fixture"]);
        v["agent_calls"]["limits"] = json!({"open":1,"children":1,"hourly":1,"total_hourly":1});
    }
    v["call_stop"] = json!(true);
    v["call_view"] = json!(true);
    v["call_clear"] = json!(true);
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let g = grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    Ok((host, ws, g, cfg, key, enc, start, prompt))
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn agent_list_does_not_admit_tasks() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = parent(root.path(), "list").await?;
    let answer = ask(&mut ws, &g, invoke("calls.start", task())).await?;
    assert_eq!(answer["state"], "error");
    let present = invoke(
        "docs.present",
        json!({"source":{"kind":"workspace_file","path":"a.md"}}),
    );
    assert_eq!(ask(&mut ws, &g, present).await?["state"], "error");
    let closed = help(&mut ws, &g, "sessions").await?;
    assert_eq!(closed["error"]["code"], "capability_disabled", "{closed}");
    let list = ask(&mut ws, &g, invoke("calls.list", json!({}))).await?;
    assert_eq!(list["value"]["calls"], json!([]), "{list}");
    host.stop().await
}
/// The Machine forwards what the agent wrote. The line serves all its workers.
#[tasks::test]
#[ignore = "staged Pack"]
async fn arguments_beyond_the_tree_limits_refuse_only_their_request() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = parent(root.path(), "tasks").await?;
    for tree in [
        format!("{}0{}", "[".repeat(80), "]".repeat(80)),
        format!("[{}0]", "0,".repeat(262_144)),
    ] {
        let action = invoke("calls.list", json!("HERE"));
        let text = json!({"type":"event","event":{"event":"managed_call","request_id":"deep","grant":g,"action":action}})
            .to_string()
            .replace("\"HERE\"", &tree);
        ws.send(Message::Text(text.into())).await?;
        let reply = control(&mut ws).await?;
        assert_eq!(reply["request_id"], "deep");
        let error = &reply["response"]["error"];
        assert_eq!(error["code"], "invalid_argument", "{reply}");
        assert_eq!(error["admission"], "not_submitted", "{reply}");
        // The same line answers the next request.
        let list = ask(&mut ws, &g, invoke("calls.list", json!({}))).await?;
        assert_eq!(list["value"]["calls"], json!([]), "{list}");
    }
    // The worker reports the same arguments as part of the tool call. Such an
    // event takes its place in the session and leaves it to a person.
    let update =
        json!({"sessionUpdate":"tool_call","toolCallId":"t","title":"t","rawInput":"HERE"});
    let text = json!({"type":"runtime","frame":{"type":"worker_event","session_id":"n-a","worker_epoch":"w","runtime_seq":2,"event":{"event":"update","update":update}}})
        .to_string()
        .replace("\"HERE\"", &format!("{}0{}", "[".repeat(80), "]".repeat(80)));
    ws.send(Message::Text(text.into())).await?;
    loop {
        let frame = &read(&mut ws).await?["frame"];
        if frame["type"] == "ack" && frame["runtime_seq"] == 2 {
            break;
        }
    }
    ask(&mut ws, &g, invoke("calls.list", json!({}))).await?;
    let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
    assert!(page["summary"]["issue"].is_object(), "{page}");
    host.stop().await
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn closed_actions_have_no_receipt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = parent(root.path(), "tasks").await?;
    for name in [
        "approve",
        "resume",
        "end_worker",
        "end_anyway",
        "dismiss",
        "reevaluate",
        "steer",
        "prompt",
        "create",
        "stop",
        "sessions.create",
        "control.apply",
        "queue.submit",
        "review.start",
        "docs.present",
        "calls.start_extra",
    ] {
        assert_eq!(
            ask(&mut ws, &g, invoke(name, json!({}))).await?["state"],
            "error",
            "{name}"
        );
    }
    for field in [
        "parent",
        "session",
        "caller",
        "session_id",
        "child",
        "notify",
        "kind",
    ] {
        let mut q = task();
        q[field] = json!("n-b");
        assert_eq!(
            ask(&mut ws, &g, invoke("calls.start", q)).await?["state"],
            "error",
            "{field}"
        );
    }
    for p in [
        "claude",
        "claude-code",
        "claude-deepseek",
        "anthropic",
        "claude-code.anthropic.subscription",
    ] {
        let mut q = task();
        q["provider"] = json!(p);
        assert_eq!(
            ask(&mut ws, &g, invoke("calls.start", q)).await?["error"]["code"],
            "provider_refused"
        );
    }
    for bad in [
        json!({"kind":"agent_status","session":"n-b"}),
        json!({"kind":"agent_read","code":"return 1"}),
        json!({"kind":"mcp"}),
        json!({"kind":"start"}),
        json!({"kind":"agent_invoke","action":"calls.start","arguments":task()}),
    ] {
        assert_eq!(ask(&mut ws, &g, bad).await?["state"], "error");
    }
    let status = ask(&mut ws, &g, json!({"kind":"agent_status"})).await?;
    assert_eq!(status["state"], "ok", "{status}");
    assert_eq!(status["session"]["id"], "n-a", "{status}");
    assert_eq!(status["session"]["drafts"], 0);
    assert_eq!(status["calls"]["enabled"], true);
    assert_eq!(status["control"]["writes"], true);
    let blitz = help(&mut ws, &g, "blitz").await?["value"].take();
    assert_eq!(
        blitz["manifest_revision"],
        status["blitz_manifest_revision"]
    );
    assert_eq!(blitz["revision"], status["revision"]);
    let manifest = &blitz["help"]["manifest"]["operations"];
    assert!(manifest.as_array().is_some_and(|all| {
        all.iter()
            .any(|op| op["name"] == "calls.start" && op["action"]["long_running"] == true)
    }));
    let card = help(&mut ws, &g, "models.facts.gpt-6.2-sol").await?;
    assert_eq!(card["value"]["vendor"], "openai", "{card}");
    let none = help(&mut ws, &g, "models.facts.none").await?;
    assert_eq!(none["error"]["code"], "unknown_topic", "{none}");
    for topic in ["actions", "calls", "review", "calls.start", "receipts.get"] {
        let help = help(&mut ws, &g, topic).await?;
        assert!(
            help["value"]["types"]
                .as_str()
                .is_some_and(|s| s.contains("calls.start")
                    && s.contains("preset")
                    && s.contains("purpose is exactly task or review")
                    && s.contains("commit and base belong to reviews only")
                    && s.contains("calls.result {call,offset?,chars?}")
                    && s.contains("chars may be 1 to 12000")
                    && s.contains("With a state other than finished")
                    && s.contains("earlier counts messages")),
            "{topic} {help}"
        );
    }
    for (op, field) in [
        ("calls.start", "design_review"),
        ("calls.result", "result.range.next"),
    ] {
        let card = help(&mut ws, &g, op).await?["value"].take();
        assert_eq!(card["operation"], op);
        assert!(card["types"].as_str().unwrap().contains(field));
    }
    // The old answer names only what works, and a missing one says so.
    let index = help(&mut ws, &g, "index").await?["value"].take();
    assert_eq!(index["api"], "cowboy-ts-v1");
    assert_eq!(index["profile"], "v2_compact");
    assert_eq!(
        index["actions"],
        json!([
            "calls.inspect",
            "calls.wait",
            "calls.observe",
            "calls.capabilities",
            "calls.start",
            "calls.continue",
            "calls.get",
            "calls.result",
            "calls.list",
            "calls.cancel",
            "widgets.publish",
            "widgets.update",
            "widgets.list",
            "widgets.read",
            "control.list",
            "control.describe",
            "control.read",
            "control.apply",
            "accounts.update",
            "accounts.revoke",
            "accounts.login_start",
            "accounts.promote_native_login",
            "accounts.login_cancel",
            "accounts.login_cancel_request",
            "accounts.reconcile",
            "accounts.transition_plan",
            "accounts.transition_reconcile",
            "accounts.login_options",
            "accounts.logins",
            "accounts.login_status",
            "accounts.revocation_status",
            "accounts.transition_status",
            "accounts.browser",
            "browsers.list",
            "session.info",
            "session.usage",
            "session.queue",
            "session.drafts",
            "session.message",
            "session.events",
            "session.history",
            "session.event",
            "session.search",
            "sessions.info",
            "sessions.list",
            "sessions.history",
            "sessions.event",
            "sessions.events",
            "sessions.search",
            "sessions.usage",
            "sessions.queue",
            "sessions.drafts",
            "sessions.message",
            "configuration.read",
            "configuration.schema",
            "models.resolve",
            "accounts.list",
            "accounts.usage",
            "machines.list",
            "machines.read"
        ])
    );
    let sdk = help(&mut ws, &g, "calls").await?["value"]["types"].take();
    assert!(sdk.as_str().unwrap().contains("inspect(call_id: string)"));
    let both = help(&mut ws, &g, "calls,review").await?["value"].take();
    assert_eq!(both["revision"], index["revision"]);
    assert_eq!(
        both["topics"]["calls"],
        help(&mut ws, &g, "calls").await?["value"]
    );
    let history = help(&mut ws, &g, "sessions.history").await?;
    let types = history["value"]["types"]
        .as_str()
        .context("sessions help")?;
    for name in index["actions"].as_array().context("actions")? {
        if let Some(method) = name.as_str().and_then(|op| op.strip_prefix("sessions.")) {
            assert!(types.contains(&format!("\n    {method}(")), "{method}");
        }
    }
    for missing in ["review.start", "swarm", "docs", "calls,docs"] {
        let answer = help(&mut ws, &g, missing).await?;
        assert_eq!(answer["error"]["code"], "capability_disabled", "{answer}");
        assert!(
            answer["error"]["message"]
                .as_str()
                .is_some_and(|s| s.contains("is not available in the new Matrix"))
        );
    }
    // The owner left out the code queries, and the answer says so.
    for dropped in ["code.search", "calls,code"] {
        let answer = help(&mut ws, &g, dropped).await?;
        assert_eq!(answer["error"]["code"], "capability_disabled", "{answer}");
        assert!(
            answer["error"]["message"]
                .to_string()
                .contains("owner left this out")
        );
    }
    for (name, code) in [
        ("process.run", "unknown_operation"),
        ("code.search", "capability_disabled"),
    ] {
        let answer = ask(&mut ws, &g, invoke(name, json!({}))).await?;
        assert_eq!(answer["error"]["code"], code);
        assert_eq!(answer["error"]["admission"], "not_submitted");
    }
    for topic in [
        "calls,calls",
        "calls,unknown",
        "actions,index,skills,read,docs",
        r#"calls"); return evil("calls"#,
    ] {
        let bad=ask(&mut ws,&g,json!({"kind":"agent_read","language":"js","code":format!(r#"return await cowboy.api.help("{topic}");"#)})).await?;
        assert_eq!(bad["state"], "error");
        assert!(
            bad["error"]["message"]
                .as_str()
                .is_some_and(|s| s.contains("matrix_read"))
        );
    }
    let mut free = task();
    free["purpose"] = json!("analysis");
    let refused = ask(&mut ws, &g, invoke("calls.start", free)).await?;
    assert_eq!(refused["error"]["code"], "invalid_argument");
    assert_eq!(refused["error"]["admission"], "not_submitted");
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|s| s.starts_with("purpose is refused: task or review.")),
        "{refused}"
    );
    let receipt = json!({"kind":"agent_invoke","action":"receipts.get","arguments":{"domain":"calls","operation":"op"}});
    let missing = ask(&mut ws, &g, receipt).await?;
    assert_eq!(missing["state"], "ok");
    assert_eq!(missing["value"], Value::Null);
    assert_eq!(
        ask(&mut ws, &g, invoke("calls.list", json!({}))).await?["value"]["calls"],
        json!([])
    );
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn task_receipt_and_legacy_reads_share_the_parent() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = parent(root.path(), "tasks").await?;
    let start = invoke("calls.start", task());
    let result = ask(&mut ws, &g, start.clone()).await?;
    assert_eq!(result["state"], "ok", "{result}");
    let call = result["value"]["call"].clone();
    assert!(call.as_str().unwrap().starts_with("c-"));
    assert_eq!(ask(&mut ws, &g, start).await?, result);
    for action in [
        json!({"kind":"observe","request_id":"op"}),
        json!({"kind":"inspect","call_id":call}),
        json!({"kind":"wait","call_id":call,"timeout_ms":1}),
    ] {
        let reply = ask(&mut ws, &g, action).await?;
        assert_eq!(reply["call_id"], call, "{reply}");
    }
    let list = ask(&mut ws, &g, invoke("calls.list", json!({}))).await?;
    assert_eq!(list["value"]["calls"], json!([result["value"]]));
    host.stop().await
}

pub(in super::super) async fn grant(ws: &mut Socket) -> Result<Value> {
    let install = control(ws).await?;
    assert_eq!(install["request"]["service_id"], SERVICE_ID);
    assert_eq!(install["request"]["machine_id"], "fixture");
    let g = install["request"]["action"]["grant"].clone();
    assert_eq!(g["parent_session_id"], "n-a");
    let ack = json!({"type":"event","event":{"event":"execution_response","request_id":install["request_id"],"response":{"kind":"call_gateway"}}});
    ws.send(Message::Text(ack.to_string().into())).await?;
    Ok(g)
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn missing_policy_installs_no_gateway() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let start = read(&mut ws).await?;
    assert_eq!(
        start["frame"]["command"]["command"], "ensure_session",
        "{start}"
    );
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn person_can_prompt_a_task_child() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = parent(root.path(), "tasks").await?;
    let result = ask(&mut ws, &g, invoke("calls.start", task())).await?;
    assert_eq!(result["state"], "ok", "{result}");
    api(&host,&json!({"tag":"prompt","operation":"person","session":result["value"]["child"],"text":"follow up"})).await?;
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn review_continuation_after_mode_change() -> Result<()> {
    continuation("review").await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn task_continuation_after_mode_change() -> Result<()> {
    continuation("task").await
}

async fn continuation(purpose: &str) -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g, cfg, key, enc, start, _) = setup(root.path(), "reviews").await?;
    let review = json!({"provider":"codex","title":"diff","purpose":"review","text":"check","base":"a".repeat(40),"commit":"b".repeat(40)});
    let first = if purpose == "review" { review } else { task() };
    let result = ask(&mut ws, &g, invoke("calls.start", first)).await?;
    assert_eq!(result["state"], "ok", "{result}");
    let id = &result["value"]["call"];
    drop(ws);
    host.stop().await?;
    // Simulate the first call at rest, as in the call budget fixture.
    Journal::open(&root.path().join("ledger"),&root.path().join("witness"))?.write_with(|tx|{
        assert_eq!(tx.execute("UPDATE agent_calls SET state='finished',ended_ms=1,notice='queued',notice_text='done' WHERE call=?",[id.as_str().unwrap()])?,1);
        // Its turn had begun, so its own answer can be asked for.
        assert_eq!(tx.execute("UPDATE service_ops SET attempt='first' WHERE session=? AND attempt IS NULL",[result["value"]["child"].as_str().unwrap()])?,1);
        Ok(())
    })?;
    let mut worker = snapshot(&start);
    worker["generation"] = start["session"]["generation"].clone();
    let mut next = invoke("calls.continue", json!({"call":id,"text":"check again"}));
    next["operation"] = json!("again");
    for mode in ["tasks", "reviews"] {
        let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
        v["agent_calls"]["mode"] = json!(mode);
        v["reviews"] = json!(mode == "reviews");
        fs::write(&cfg, v.to_string())?;
        let host = Process::start(&cfg).await?;
        let mut ws = workers::inventory(&host, &key, &enc, worker.clone()).await?;
        let g = grant(&mut ws).await?;
        let answer = ask(&mut ws, &g, next.clone()).await?;
        if mode == "tasks" && purpose == "review" {
            assert_eq!(answer["error"]["code"], "reviews_disabled", "{answer}");
            let receipt=ask(&mut ws,&g,json!({"kind":"agent_invoke","action":"receipts.get","arguments":{"domain":"calls","operation":"again"}})).await?;
            assert_eq!(receipt["state"], "ok", "{receipt}");
            assert_eq!(receipt["value"], Value::Null);
        } else {
            assert_eq!(answer["value"]["purpose"], purpose, "{answer}");
            assert_eq!(answer["value"]["child"], result["value"]["child"]);
            if mode == "reviews" {
                let rounds = [
                    id.as_str().unwrap(),
                    answer["value"]["call"].as_str().unwrap(),
                ];
                every_round(&host, purpose, rounds).await?;
            }
        }
        drop(ws);
        host.stop().await?;
    }
    if let Some(bin) = std::env::var_os("RETURN_SERVICE") {
        anchors_survive_return(root.path(), &cfg, Path::new(&bin)).await?;
    }
    Ok(())
}

/// Each round of a continued call has its own place, state and times.
async fn every_round(host: &Process, purpose: &str, [first, second]: [&str; 2]) -> Result<()> {
    let plain = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let reading = format!("{plain}{}: call_rounds\r\n", service::http::READS);
    let path = "/v1/reviews/read";
    let list = async |headers: &str| -> Result<Value> {
        let (status, page) = host
            .request(path, Some(r#"{"session":"n-a"}"#), headers)
            .await?;
        ensure!(status == 200, "{status} {page}");
        Ok(serde_json::from_str::<Value>(&page)?["calls"].take())
    };
    let rounds = list(&reading).await?;
    assert_eq!(rounds.as_array().map(Vec::len), Some(2), "{rounds}");
    assert_eq!(rounds[0]["call"], second);
    assert_eq!(rounds[0]["state"], "open");
    assert!(rounds[0]["created_ms"].is_u64() && rounds[0]["ended_ms"].is_null());
    assert_eq!(rounds[1]["call"], first);
    assert_eq!(rounds[1]["state"], "finished");
    assert_eq!(rounds[1]["ended_ms"], 1);
    assert_eq!(rounds[0]["child"], rounds[1]["child"]);
    // A page from before gets reviews only, and no field it does not know.
    let before = list(&plain).await?;
    let count = if purpose == "review" { 2 } else { 0 };
    assert_eq!(before.as_array().map(Vec::len), Some(count), "{before}");
    assert!(!before.to_string().contains("_ms"), "{before}");
    let own = json!({"session":"n-a","result":{"call":first}}).to_string();
    assert_eq!(host.request(path, Some(&own), &reading).await?.0, 200);
    if purpose == "task" {
        assert_eq!(host.request(path, Some(&own), &plain).await?.0, 409);
    }
    let anchors = anchored(host).await?;
    let ids: Vec<_> = anchors.iter().map(|(_, id)| id.as_str()).collect();
    assert_eq!(ids, [Some(first), Some(second)]);
    Ok(())
}

/// The started calls in the transcript of the parent, with their positions.
async fn anchored(host: &Process) -> Result<Vec<(u64, Value)>> {
    Ok(events_of(host)
        .await?
        .into_iter()
        .filter(|(_, event)| event["update"]["sessionUpdate"] == "cowboy_call_anchor")
        .map(|(at, event)| (at, event["update"]["callId"].clone()))
        .collect())
}

async fn events_of(host: &Process) -> Result<Vec<(u64, Value)>> {
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, page) = host
        .request("/v1/transcript", Some(r#"{"session":"n-a"}"#), &headers)
        .await?;
    ensure!(status == 200, "{status} {page}");
    let page: Value = serde_json::from_str(&page)?;
    page["events"]
        .as_array()
        .context("events")?
        .iter()
        .map(|event| {
            let frame: Value = serde_json::from_str(event["frame"].as_str().context("frame")?)?;
            Ok((
                event["position"].as_u64().context("position")?,
                frame["frame"]["event"].clone(),
            ))
        })
        .collect()
}

/// An older service keeps the positions of the anchors, shows nothing there,
/// and this one finds them again afterwards.
async fn anchors_survive_return(root: &Path, cfg: &Path, older: &Path) -> Result<()> {
    let host = Process::start(cfg).await?;
    let (all, anchors) = (events_of(&host).await?, anchored(&host).await?);
    ensure!(anchors.len() == 2, "no anchors to return with");
    host.stop().await?;
    // The layout that next/install/rollback.py hands to the older reader.
    let copy = tempfile::tempdir()?;
    fs::create_dir(copy.path().join("ledger"))?;
    for file in fs::read_dir(root.join("ledger"))? {
        let file = file?;
        fs::copy(
            file.path(),
            copy.path().join("ledger").join(file.file_name()),
        )?;
    }
    fs::copy(cfg, copy.path().join("config"))?;
    fs::copy(root.join("witness"), copy.path().join("generation"))?;
    fs::copy(
        root.join("witness.lock"),
        copy.path().join("generation.lock"),
    )?;
    let check = std::process::Command::new(older)
        .arg("--check-return")
        .arg(copy.path())
        .status()?;
    ensure!(check.success(), "the older service refused the ledger");
    let host = Process::start_with(cfg, older).await?;
    let seen = events_of(&host).await?;
    ensure!(anchored(&host).await?.is_empty(), "{seen:?}");
    let positions = |rows: &[(u64, Value)]| rows.iter().map(|(at, _)| *at).collect::<Vec<_>>();
    assert_eq!(positions(&seen), positions(&all));
    for (at, _) in &anchors {
        let (_, event) = seen.iter().find(|(p, _)| p == at).context("place")?;
        assert_eq!(event, &json!({"event":"presentation"}));
    }
    host.stop().await?;
    let host = Process::start(cfg).await?;
    assert_eq!(anchored(&host).await?, anchors);
    eprintln!("returned and came back with {} anchors", anchors.len());
    host.stop().await
}

#[path = "notice_limits.rs"]
mod notice_limits;

#[tasks::test]
#[ignore = "staged Pack"]
async fn person_review_uses_one_gateway_receipt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, ws, _, cfg, key, enc, start, _) = setup(root.path(), "reviews").await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let path = "/v1/reviews";
    let mut body = json!({"session":"n-a","operation":"from-page","request":{"provider":"codex","title":"diff","purpose":"review","text":"check","base":"a".repeat(40),"commit":"b".repeat(40)}});
    assert_eq!(
        host.request(path, Some(&body.to_string()), &headers)
            .await?
            .0,
        404
    );
    drop(ws);
    host.stop().await?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["reviews"] = json!(true);
    fs::write(&cfg, v.to_string())?;
    let mut worker = snapshot(&start);
    worker["generation"] = start["session"]["generation"].clone();
    let host = Process::start(&cfg).await?;
    let mut ws = workers::inventory(&host, &key, &enc, worker).await?;
    grant(&mut ws).await?;
    for (field, bad) in [
        ("provider", "claude"),
        ("purpose", "task"),
        ("base", "short"),
    ] {
        let mut q = body.clone();
        q["request"][field] = json!(bad);
        assert_ne!(
            host.request(path, Some(&q.to_string()), &headers).await?.0,
            200
        );
    }
    let first = host
        .request(path, Some(&body.to_string()), &headers)
        .await?;
    assert_eq!(first.0, 200, "{first:?}");
    assert_eq!(
        first,
        host.request(path, Some(&body.to_string()), &headers)
            .await?
    );
    body["request"]["text"] = json!("another");
    assert_ne!(
        host.request(path, Some(&body.to_string()), &headers)
            .await?
            .0,
        200
    );
    let list = host
        .request("/v1/reviews/read", Some(r#"{"session":"n-a"}"#), &headers)
        .await?;
    assert_eq!(
        serde_json::from_str::<Value>(&list.1)?["calls"],
        json!([serde_json::from_str::<Value>(&first.1)?])
    );
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn a_started_call_stands_once_in_the_callers_transcript() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut host, mut ws, g, cfg, ..) = setup(root.path(), "tasks").await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let rows = async |host: &Process, session: &str| -> Result<Vec<(u64, Value)>> {
        let ask = json!({"session":session}).to_string();
        let (status, page) = host.request("/v1/transcript", Some(&ask), &headers).await?;
        ensure!(status == 200, "{page}");
        let page: Value = serde_json::from_str(&page)?;
        let events = page["events"].as_array().context("events")?;
        ensure!(
            events
                .iter()
                .enumerate()
                .all(|(i, e)| e["position"] == i as u64 + 1),
            "positions have a hole"
        );
        let mut found = Vec::new();
        for event in events {
            let frame: Value =
                serde_json::from_str(event["frame"].as_str().context("missing frame")?)?;
            let update = &frame["frame"]["event"]["update"];
            if update["sessionUpdate"] == "cowboy_call_anchor" {
                found.push((
                    event["position"].as_u64().context("position")?,
                    update.clone(),
                ));
            }
        }
        Ok(found)
    };
    assert!(rows(&host, "n-a").await?.is_empty());
    let start = invoke("calls.start", task());
    let first = ask(&mut ws, &g, start.clone()).await?;
    assert_eq!(first["state"], "ok", "{first}");
    let shown = rows(&host, "n-a").await?;
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].1["callId"], first["value"]["call"]);
    assert_eq!(shown[0].1["origin"]["action"], "calls.start");
    // The same operation again is the same call, and the child holds no row.
    assert_eq!(ask(&mut ws, &g, start).await?, first);
    assert_eq!(rows(&host, "n-a").await?, shown);
    let child = first["value"]["child"].as_str().context("child")?;
    assert!(rows(&host, child).await?.is_empty());
    host.child.kill().await?;
    let host = Process::start(&cfg).await?;
    assert_eq!(rows(&host, "n-a").await?, shown);
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn person_stop_names_the_original_call() -> Result<()> {
    stop_child(Parent::Running).await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn person_stop_ignores_start_restrictions() -> Result<()> {
    for scenario in [
        Parent::Held,
        Parent::Review,
        Parent::Direct,
        Parent::Restarted,
        Parent::Trashed,
    ] {
        eprintln!("Stop case {scenario:?}");
        stop_child(scenario).await?;
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn person_stop_after_parent_exit() -> Result<()> {
    stop_child(Parent::Exited).await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn person_stop_after_parent_sleep() -> Result<()> {
    stop_child(Parent::Asleep).await
}

#[derive(Debug)]
enum Parent {
    Running,
    Exited,
    Asleep,
    Restarted,
    Trashed,
    Held,
    Review,
    Direct,
}

async fn sleep_parent(
    host: &Process,
    ws: &mut Socket,
    start: &Value,
    prompt: &Value,
) -> Result<()> {
    let id = &prompt["command_id"];
    event(
        ws,
        2,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
    .await?;
    event(
        ws,
        3,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    let history = json!({"tag":"history","session":"n-a"});
    awaited(async {
        // The worker is also available before turn_started reaches the ledger.
        // Wait for the parent prompt to finish before requesting sleep.
        loop {
            let page = api(host, &history).await?;
            if page["summary"]["worker"]["state"] == "available"
                && page["items"][0]["state"]["tag"] == "ended"
            {
                return Ok::<_, anyhow::Error>(());
            }
            clock::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    api(
        host,
        &json!({"tag":"end_worker","operation":"end","session":"n-a","attempt_id":id}),
    )
    .await?;
    let sleep = workers::next(ws, "hibernate_session").await?;
    assert_eq!(sleep["expected_worker_epoch"], "w");
    let mut ended = snapshot(start);
    ended["last_runtime_seq"] = json!(3);
    ended["state"] = json!("exited");
    ended["exit_detail"] = json!("hibernated");
    send(ws, json!({"type":"snapshot","worker":ended})).await?;
    awaited(async {
        while api(host, &history).await?["summary"]["worker"]["state"] != "ended" {
            clock::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
    Ok(())
}

// Checks have a renewable lease. Observe a successful renewal before the
// hold so a never-started check cannot satisfy the cancellation assertion.
async fn start_check(host: &Process, ws: &mut Socket, headers: &str) -> Result<()> {
    use super::super::files::{answer, asked_for};
    let path = "/v1/checks/n-a";
    let payload = |action: Value| json!({"type":"checks","root":"/worktrees/n-a","session":"n-a","action":action});
    let (page, sent) = tokio::join!(host.request(path, None, headers), async {
        let id = asked_for(ws, payload(json!({"kind":"list"}))).await?;
        answer(ws,&id,true,json!({"epoch":"one","apiVersion":1,"runnable":true,"declared":[{"id":"lint","format":"lines","timeoutSeconds":30}],"runs":[]})).await
    });
    sent?;
    let (status, body) = page?;
    assert_eq!(status, 200);
    let page: Value = serde_json::from_str(&body)?;
    assert_eq!(page["allowed"], true);
    let q = json!({"operation":"a","check":"lint","epoch":page["epoch"]}).to_string();
    let (reply, sent) = tokio::join!(host.request(path, Some(&q), headers), async {
        let id = asked_for(
            ws,
            payload(json!({"kind":"start","check":"lint","operation":"a","epoch":"one"})),
        )
        .await?;
        answer(ws,&id,true,json!({"status":"accepted","runId":"a","ticket":"ticket","run":{"runId":"a","check":"lint","state":"running"}})).await
    });
    sent?;
    assert_eq!(reply?.0, 200);
    let id = asked_for(
        ws,
        payload(json!({"kind":"renew","operation":"a","ticket":"ticket"})),
    )
    .await?;
    answer(ws, &id, true, json!(true)).await
}

async fn request_stop(
    host: &Process,
    cfg: &Path,
    headers: &str,
    child: &str,
    id: &str,
    direct: bool,
) -> Result<()> {
    let token = admin(cfg, "issue", "session", child).await?;
    let q = json!({"session":"n-a","call":id,"operation":"agent"});
    let r = host
        .request(
            "/v1/calls/stop",
            Some(&q.to_string()),
            &format!("Authorization: Bearer {token}\r\n"),
        )
        .await?;
    ensure!(r.0 == 403, "agent stopped it {r:?}");
    let q = json!({"session":"n-a","call":"c-none","operation":"none"});
    ensure!(
        host.request("/v1/calls/stop", Some(&q.to_string()), headers)
            .await?
            .0
            >= 400
    );
    if direct {
        let h = api(host, &json!({"tag":"history","session":child})).await?;
        let stale = json!({"tag":"stop","session":child,"operation":"stale","prompt":"old"});
        assert_eq!(
            host.request(service::PATH, Some(&stale.to_string()), headers)
                .await?
                .0,
            409
        );
        let q = json!({"tag":"stop","session":child,"operation":"direct","prompt":h["items"][0]["prompt"]});
        assert_eq!(
            host.request(service::PATH, Some(&q.to_string()), headers)
                .await?
                .0,
            200
        );
    } else {
        for (parent, status) in [("n-foreign", 403), ("n-a", 202), ("n-a", 202)] {
            let q = json!({"session":parent,"call":id,"operation":"stop1"});
            let response = host
                .request("/v1/calls/stop", Some(&q.to_string()), headers)
                .await?;
            assert_eq!(response.0, status, "{response:?}");
        }
    }
    Ok(())
}

async fn stop_child(parent: Parent) -> Result<()> {
    let root = tempfile::tempdir()?;
    let review = matches!(parent, Parent::Review);
    let mode = if review { "reviews" } else { "tasks" };
    let (mut host, mut ws, g, cfg, key, enc, original, prompt) =
        setup_with(root.path(), mode, true, false).await?;
    let args = if review {
        json!({"provider":"codex","title":"diff","purpose":"review","text":"check","base":"a".repeat(40),"commit":"b".repeat(40)})
    } else {
        task()
    };
    let frame = json!({"type":"event","event":{"event":"managed_call","request_id":"ask","grant":g,"action":invoke("calls.start",args)}});
    ws.send(Message::Text(frame.to_string().into())).await?;
    // The preparation can precede the gateway response.
    let mut prepared = None;
    let first = loop {
        let text = awaited(ws.next()).await.context("closed")??;
        let v: Value = serde_json::from_str(text.to_text()?)?;
        let cmd = &v["command"];
        match cmd["command"].as_str() {
            Some("adapter_request") => prepared = Some(cmd.clone()),
            Some("managed_call_reply") => break cmd["response"].clone(),
            _ => {}
        }
    };
    let id = first["value"]["call"].as_str().unwrap();
    let child = first["value"]["child"].as_str().unwrap();
    let request = if let Some(cmd) = prepared {
        assert_eq!(cmd["payload"]["session_id"], child);
        cmd["request_id"].clone()
    } else {
        request(&mut ws, child).await.context("child checkout")?
    };
    reply(&mut ws, request, &format!("/worktrees/{child}"), true).await?;
    let start = workers::next(&mut ws, "ensure_session")
        .await
        .context("start child")?;
    let ask = workers::ready(&mut ws, &start, "child")
        .await
        .context("child prompt")?;
    let turn = &ask["command_id"];
    send(&mut ws,json!({"type":"worker_event","session_id":child,"worker_epoch":"child","runtime_seq":2,"event":{"event":"turn_started","command_id":turn,"turn_id":turn}})).await?;
    awaited(async {
        loop {
            let h = api(&host, &json!({"tag":"history","session":child}))
                .await
                .unwrap();
            if h["items"][0]["state"]["tag"] == "running" {
                break;
            }
            clock::sleep(Duration::from_millis(30)).await;
        }
    })
    .await;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    if matches!(parent, Parent::Asleep | Parent::Trashed) {
        sleep_parent(&host, &mut ws, &original, &prompt).await?;
    } else if matches!(parent, Parent::Exited) {
        event(
            &mut ws,
            2,
            json!({"event":"status","state":"exited","detail":null}),
        )
        .await?;
        awaited(async {
            let db = rusqlite::Connection::open_with_flags(
                root.path().join("ledger/ledger.sqlite"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            while !db.query_row(
                "SELECT exited FROM service_runs WHERE session='n-a' AND worker='w'",
                [],
                |r| r.get::<_, bool>(0),
            )? {
                clock::sleep(Duration::from_millis(10)).await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await?;
    }
    if matches!(parent, Parent::Held | Parent::Direct | Parent::Review) {
        if matches!(parent, Parent::Held) {
            start_check(&host, &mut ws, &headers).await?;
        }
        let started = json!({"event":"turn_started","turn_id":prompt["command_id"],"command_id":prompt["command_id"]});
        event(&mut ws, 2, started).await?;
        event(&mut ws, 3, json!({"event":"turn_ended","turn_id":prompt["command_id"],"stop_reason":r#"error: Internal error: {"codexErrorInfo":"usageLimitExceeded"}"#})).await?;
        assert!(!wait_holds(&host).await?.is_empty());
    }
    if matches!(parent, Parent::Trashed) {
        api(
            &host,
            &json!({"tag":"trash","session":"n-a","operation":"bin"}),
        )
        .await?;
    }
    if matches!(parent, Parent::Restarted) {
        host.child.kill().await?;
        host = Process::start(&cfg).await?;
        let mut a = snapshot(&start);
        a["last_runtime_seq"] = json!(2);
        a["current_turn_id"] = turn.clone();
        a["supports_current_turn"] = json!(true);
        a["worker_epoch"] = json!("child");
        ws = workers::inventory(&host, &key, &enc, a).await?;
    }
    let direct = matches!(parent, Parent::Direct);
    request_stop(&host, &cfg, &headers, child, id, direct).await?;
    let cancel = workers::next(&mut ws, "cancel_turn").await?;
    assert_eq!(cancel["session_id"], child);
    assert_eq!(cancel["target"]["worker_epoch"], "child");
    assert_eq!(cancel["target"]["turn_id"], *turn);
    if !direct {
        let q = json!({"session":"n-a","call":id,"operation":"stop1"});
        assert_eq!(
            host.request("/v1/calls/stop", Some(&q.to_string()), &headers)
                .await?
                .0,
            202
        );
    }
    let wait = if matches!(parent, Parent::Held) {
        1500
    } else {
        250
    };
    assert!(
        timeout(Duration::from_millis(wait), async {
            while let Some(m) = ws.next().await {
                let m = m.unwrap();
                let text = m.to_text().unwrap();
                assert!(!text.contains("cancel_turn"), "duplicate Stop");
                assert!(
                    !text.contains("\"renew\""),
                    "check lease renewed during hold"
                );
            }
        })
        .await
        .is_err()
    );
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn person_clear_only_settled_calls_and_restore_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g, cfg, ..) = setup(root.path(), "tasks").await?;
    let first = ask(&mut ws, &g, invoke("calls.start", task())).await?;
    let id = &first["value"]["call"];
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let q = json!({"session":"n-a","operation":"clear","call_ids":[id,"other"],"dismissed":true});
    let path = "/v1/calls/dismiss";
    assert_eq!(
        host.request(path, Some(&q.to_string()), &headers).await?.0,
        409
    );
    drop(ws);
    host.stop().await?;
    Journal::open(&root.path().join("ledger"),&root.path().join("witness"))?.write_with(|tx|{
        assert_eq!(tx.execute("UPDATE agent_calls SET state='finished',ended_ms=1,notice='queued',notice_text='done' WHERE call=?",[id.as_str().unwrap()])?,1);
        Ok(())
    })?;
    // Use a real settled call and its actual parent. An unknown parent or
    // an open call would conflict even without the ownership check.
    let owner = |subject: &str| -> Result<()> {
        Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?.write_with(|tx| {
            let bytes: Vec<u8> = tx.query_row(
                "SELECT registration FROM service_sessions WHERE session='n-a'",
                [],
                |r| r.get(0),
            )?;
            let mut registration: Value = serde_json::from_slice(&bytes)?;
            registration["owner"] = json!({"Person": subject});
            tx.execute(
                "UPDATE service_sessions SET registration=? WHERE session='n-a'",
                [serde_json::to_vec(&registration)?],
            )?;
            Ok(())
        })
    };
    owner("other")?;
    let foreign = Process::start(&cfg).await?;
    assert_eq!(
        foreign
            .request(path, Some(&q.to_string()), &headers)
            .await?
            .0,
        409
    );
    foreign.stop().await?;
    owner("person")?;
    let host = Process::start(&cfg).await?;
    let read = json!({"session":"n-a","call_ids":[id]});
    let mut undo = q.clone();
    undo["operation"] = json!("undo");
    undo["dismissed"] = json!(false);
    for (request, hidden) in [(&q, true), (&undo, false), (&q, false)] {
        let (code, body) = host
            .request(path, Some(&request.to_string()), &headers)
            .await?;
        assert_eq!(code, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body)?,
            json!({"call_ids":[id]})
        );
        let (_, list) = host
            .request("/v1/calls/hidden", Some(&read.to_string()), &headers)
            .await?;
        assert_eq!(list.contains(id.as_str().unwrap()), hidden);
    }
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn literal_skill_read_is_bound_to_the_live_gateway_grant() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["agent_calls"] = json!({"mode":"tasks"});
    v["settings_integration"] = json!(true);
    v["settings_usage"] = json!(true);
    v["draft_library"] = json!(true);
    for flag in [
        "settings_about",
        "settings_layout",
        "settings_quota",
        "agent_layout",
        "agent_resources",
        "folders",
        "folder_defaults",
    ] {
        v[flag] = json!(true);
    }
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let g = grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    workers::ready(&mut ws, &start, "w").await?;
    let code = r#"return await matrix.skills.load("dispatch-plan")"#;
    let legacy = json!({"kind":"agent_read","code":code});
    let plan = ask(&mut ws, &g, legacy.clone()).await?;
    assert_eq!(plan["value"]["id"], "dispatch-plan", "{plan}");
    assert_eq!(plan["value"]["config"]["default_max_parallel"], 3);
    for change in [
        json!({"language":"ts"}),
        json!({"format":"module"}),
        json!({"code":format!("{code}; return 1")}),
    ] {
        let mut unsupported = legacy.clone();
        unsupported
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let result = ask(&mut ws, &g, unsupported).await?;
        assert_eq!(result["error"]["code"], "only_calls_help", "{result}");
    }
    let read = |code: &str| json!({"kind":"agent_read","language":"js","code":code});
    let r = ask(
        &mut ws,
        &g,
        read("return await matrix.skills.load(\"review\")"),
    )
    .await?;
    assert_eq!(r["value"]["id"], "review", "{r}");
    assert_eq!(r["value"]["config_revision"], 0);
    {
        let binding = format!(
            "{:x}",
            <sha2::Sha256 as sha2::Digest>::digest("matrix.gui.off:person")
        );
        let headers = format!(
            "Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nMatrix-Library: {binding}\r\n"
        );
        let create = json!({"document_id":"doc","operation_id":"create","expected_revision":0,"change":{"type":"create","kind":"document","body":"one","title":"Draft","parent_id":null,"attachments":[]}});
        let (status, body) = host
            .request(
                "/v1/drafts/library/mutations",
                Some(&create.to_string()),
                &headers,
            )
            .await?;
        assert_eq!(status, 200, "{body}");
        let list = observation(&mut ws, &g, "documents.list", json!({})).await?;
        assert_eq!(list["value"][0]["id"], "doc", "{list}");
        let detail = observation(
            &mut ws,
            &g,
            "documents.read",
            json!({"id":"doc","offset":1}),
        )
        .await?;
        assert_eq!(detail["value"]["body"], "ne", "{detail}");
    }
    let schema = observation(&mut ws, &g, "preferences.schema", json!({})).await?;
    assert_eq!(
        schema["value"]["scopes"]["about"]["write"], "preferences.update",
        "{schema}"
    );
    let layout = observation(&mut ws, &g, "preferences.get", json!({"scope":"about"})).await?;
    let identity = &layout["value"]["choices"]["usage_order"][0]["identity_id"];
    assert!(
        identity.as_str().is_some_and(|s| s.starts_with("bound-")),
        "{layout}"
    );
    let change = invoke(
        "preferences.update",
        json!({"scope":"about","expected_revision":0,"changes":{"usage_top_bar_hidden":[identity]}}),
    );
    let saved = ask(&mut ws, &g, change).await?;
    assert_eq!(saved["value"]["preferences"]["revision"], 1, "{saved}");
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, body) = host.request("/v1/settings/layout", None, &headers).await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body)?["preferences"]["values"]["usage_top_bar_hidden"],
        json!([identity])
    );
    for scope in ["skills", "about", "code"] {
        assert!(schema["value"]["scopes"][scope].is_object(), "{schema}");
        let x = observation(&mut ws, &g, "preferences.get", json!({"scope":scope})).await?;
        if scope == "code" {
            assert_eq!(x["value"]["session_id"], "n-a", "{x}");
        } else {
            assert_eq!(x["value"]["preferences"]["scope"], scope, "{x}");
        }
    }
    let create = json!({"operation":"folder","change":{"tag":"create","id":"f-1","name":"Work"}});
    let (status, body) = host
        .request("/v1/folders", Some(&create.to_string()), &headers)
        .await?;
    assert_eq!(status, 200, "{body}");
    let code = |expected: Value, change: Value| json!({"scope":"code","folder_id":"f-1","expected":expected,"change":change});
    let automatic = json!({"directory":null});
    for (n, (args, want)) in [
        (code(json!({}), json!({"directory":"project"})), "ok"),
        (code(json!({}), automatic.clone()), "revision_conflict"),
        (
            code(json!({"directory":"project"}), json!({"directory":"/etc"})),
            "invalid_argument",
        ),
        (
            code(json!({"directory":"project"}), json!({})),
            "invalid_argument",
        ),
        (
            code(json!({"directory":"project"}), automatic.clone()),
            "ok",
        ),
        (
            json!({"scope":"code","expected":{},"change":automatic}),
            "capability_disabled",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut q = invoke("preferences.update", args);
        q["operation"] = json!(format!("code-{n}"));
        let done = ask(&mut ws, &g, q.clone()).await?;
        let said = done["error"]["code"].as_str().unwrap_or("ok");
        assert_eq!(said, want, "{done}");
        if want == "ok" {
            assert_eq!(ask(&mut ws, &g, q).await?, done);
        }
    }
    let code = observation(&mut ws, &g, "preferences.get", json!({"scope":"code"})).await?;
    assert_eq!(
        code["value"]["directories"][0]["override"],
        json!({"directory":null}),
        "{code}"
    );
    let usage = observation(&mut ws, &g, "usage.list", json!({})).await?;
    assert_eq!(usage["value"]["refresh_interval_ms"], 300_000, "{usage}");
    let scope = &usage["value"]["accounts"][0]["account"];
    assert!(scope.is_string(), "{usage}");
    let page = observation(&mut ws, &g, "usage.read", json!({"account":scope})).await?;
    assert_eq!(page["value"]["available"], false, "{page}");
    assert_eq!(page["value"]["section"], "quota");
    assert_eq!(
        observation(
            &mut ws,
            &g,
            "usage.read",
            json!({"account":scope,"section":"login"})
        )
        .await?["error"]["code"],
        "invalid_argument"
    );
    let list = observation(&mut ws, &g, "skills.list", json!({})).await?;
    assert_eq!(list["value"]["ttlMs"], 300000, "{list}");
    let uri = &r["value"]["uri"];
    let entry = observation(&mut ws, &g, "skills.get", json!({"uri":uri})).await?;
    assert_eq!(
        entry["value"]["skill"]["resources"][0]["digest"],
        r["value"]["digest"]
    );
    assert_eq!(
        observation(&mut ws, &g, "skills.read", json!({"uri":uri})).await?["value"]["text"],
        r["value"]["skill_md"]
    );
    assert_eq!(
        observation(&mut ws, &g, "skills.load", json!({"id":"review"})).await?,
        r
    );
    assert_eq!(
        observation(&mut ws, &g, "skills.config", json!({"group":"review"})).await?["value"]["config"],
        r["value"]["config"]
    );
    assert_eq!(
        observation(&mut ws, &g, "skills.config", json!({"group":"upgrade"})).await?["value"]["read_only"],
        true
    );
    let prompt = observation(
        &mut ws,
        &g,
        "skills.prompt",
        json!({"name":"review","args":{"request":"检查"}}),
    )
    .await?;
    assert!(
        prompt["value"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap()
            .ends_with("检查")
    );
    assert_eq!(
        observation(
            &mut ws,
            &g,
            "skills.config",
            json!({"group":"review","owner":"other"})
        )
        .await?["error"]["code"],
        "invalid_argument"
    );
    assert_eq!(
        observation(
            &mut ws,
            &g,
            "skills.get",
            json!({"uri":"skill://review@000000000000/SKILL.md"})
        )
        .await?["error"]["code"],
        "skill_not_found"
    );
    assert_eq!(
        ask(
            &mut ws,
            &g,
            read("return await matrix.skills.load(\"review\",\"other\")")
        )
        .await?["state"],
        "error"
    );
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn editor_off_preserves_saved_refusal_across_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, ws, _, cfg, key, enc, start, _) = setup(root.path(), "tasks").await?;
    drop(ws);
    host.stop().await?;
    let db = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
    db.write_with(|tx| {
        let denied = json!({"provider":"codex","revision":1,"settings":{
            "enabled":false,"targets":["codex"],"preferred":"auto","concurrent":1,"per_turn":4
        }});
        assert_eq!(
            tx.execute(
                "INSERT INTO service_agent_defaults
            SELECT json_extract(CAST(registration AS TEXT),'$.owner.Person'),'codex',?
            FROM service_sessions WHERE session='n-a'",
                [serde_json::to_vec(&denied)?]
            )?,
            1
        );
        Ok(())
    })?;
    drop(db);
    let mut worker = snapshot(&start);
    worker["generation"] = start["session"]["generation"].clone();
    let host = Process::start(&cfg).await?;
    let mut ws = workers::inventory(&host, &key, &enc, worker).await?;
    let g = grant(&mut ws).await?;
    let reply = ask(&mut ws, &g, invoke("calls.start", task())).await?;
    tool_refusal(&reply);
    let list = ask(&mut ws, &g, invoke("calls.list", json!({}))).await?;
    assert_eq!(list["value"]["calls"], json!([]), "{list}");
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn disabled_session_tiers_refuse_an_inherited_task_before_submission() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["settings_agents"] = json!(true);
    v["session_tiers"] = json!(false);
    v["agent_calls"] = json!({"mode":"tasks"});
    fs::write(&cfg, v.to_string())?;
    let db = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
    db.write_with(|tx|{
        tx.execute_batch("CREATE TABLE service_agent_defaults(owner TEXT NOT NULL,provider TEXT NOT NULL,policy BLOB NOT NULL,PRIMARY KEY(owner,provider)) STRICT;")?;
        let global = json!({"provider":"codex","revision":1,"settings":{"targets":["codex"],"enabled":true,"preferred":"auto","per_turn":4,"concurrent":1,"codex_preset":"luna-6-low"}});
        tx.execute("INSERT INTO service_agent_defaults VALUES('person','codex',?)",[serde_json::to_vec(&global)?])?;
        Ok(())
    })?;
    drop(db);
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let g = grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    workers::ready(&mut ws, &start, "w").await?;
    let denied = ask(&mut ws, &g, invoke("calls.start", task())).await?;
    assert_eq!(denied["error"]["admission"], "not_submitted", "{denied}");
    assert_eq!(denied["error"]["code"], "preset_refused");
    drop(ws);
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn session_tier_is_owner_selected_and_saved_with_child() -> Result<()> {
    tier(false, "astra-6-3-medium", "gpt-6.3-astra", "medium").await?;
    tier(true, "astra-6-3-medium", "gpt-6.3-astra", "medium").await?;
    tier(true, "luna-6-low", "gpt-6-luna", "low").await?;
    Ok(())
}
async fn tier(explicit: bool, preset: &str, model: &str, effort: &str) -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    for field in [
        "settings_agents",
        "session_tools",
        "session_tiers",
        "session_options",
    ] {
        v[field] = json!(true);
    }
    v["agent_calls"] = json!({"mode":"tasks"});
    fs::write(&cfg, v.to_string())?;
    let db = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
    db.write_with(|tx|{
        tx.execute_batch("CREATE TABLE IF NOT EXISTS service_session_tools(session TEXT PRIMARY KEY, policy TEXT NOT NULL) STRICT;")?;
        tx.execute("INSERT INTO service_session_tools VALUES('n-a',?)",[json!({"session":"n-a","provider":"codex","revision":1,"base":0,"rules":{"targets":["codex"],"codex_preset":preset}}).to_string()])?;
        Ok(())
    })?;
    drop(db);
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let g = grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    workers::ready(&mut ws, &start, "w").await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let reset = json!({"session":"n-a","change":{"session":"n-a","provider":"codex","base":0,"revision":1}});
    assert_eq!(
        host.request("/v1/session-tools", Some(&reset.to_string()), &headers)
            .await?
            .0,
        428
    );
    let help=ask(&mut ws,&g,json!({"kind":"agent_read","language":"js","code":r#"return await cowboy.api.help("calls.start");"#})).await?;
    assert!(
        help["value"]["types"]
            .as_str()
            .is_some_and(|v| v.contains(preset)),
        "{help}"
    );
    let resolved = observation(
        &mut ws,
        &g,
        "models.resolve",
        json!({"intents":[{"role":"analyst","provider":"codex"}]}),
    )
    .await?;
    assert_eq!(
        resolved["value"]["resolutions"][0]["binding"]["preset"], preset,
        "{resolved}"
    );
    let mut forged = task();
    forged["preset"] = json!("astra-6-3-max");
    assert_eq!(
        ask(&mut ws, &g, invoke("calls.start", forged)).await?["state"],
        "error"
    );
    let mut wrong_provider = task();
    wrong_provider["provider"] = json!("antigravity");
    wrong_provider["preset"] = json!("gemini-helium-low");
    let denied = ask(&mut ws, &g, invoke("calls.start", wrong_provider)).await?;
    assert_eq!(denied["error"]["admission"], "not_submitted");
    assert!(
        denied["error"]["message"]
            .as_str()
            .is_some_and(|s| s.contains(preset))
    );
    for wrong in ["astra-6-3-low", "gemini-neon-high", "opus-high", "unknown"] {
        let mut denied = task();
        denied["preset"] = json!(wrong);
        let reply = ask(&mut ws, &g, invoke("calls.start", denied)).await?;
        assert_eq!(reply["state"], "error");
        assert_eq!(reply["error"]["admission"], "not_submitted");
        assert!(
            reply["error"]["message"]
                .as_str()
                .is_some_and(|s| s.contains(preset)),
            "{reply}"
        );
    }
    let mut args = task();
    if explicit {
        args["preset"] = json!(preset);
    }
    let result = ask(&mut ws, &g, invoke("calls.start", args)).await?;
    assert_eq!(result["state"], "ok", "{result}");
    let child = result["value"]["child"].as_str().context("child")?;
    let call = &result["value"]["call"];
    let seen = observation(&mut ws, &g, "calls.inspect", json!({"call_id":call})).await?;
    assert_eq!(seen["value"]["preset"], preset, "{seen}");
    assert_eq!(seen["value"]["configuration"]["model"], model);
    let intents = json!({"intents":[{"role":"analyst","child_session_id":child},
        {"role":"analyst","escalated_from":call},{"role":"analyst","escalated_from":"other"},
        {"role":"implementer"}]});
    let rows =
        observation(&mut ws, &g, "models.resolve", intents).await?["value"]["resolutions"].clone();
    assert_eq!(
        rows[0]["binding"],
        json!({"provider":"codex","preset":preset,"model":model,"effort":effort})
    );
    assert_eq!(
        rows[0]["why"][1],
        json!({"step":"continuation","locked":true})
    );
    // The owner chose one preset, so nothing is above it.
    assert_eq!(rows[1]["refusal"]["code"], "preset_unavailable", "{rows}");
    assert_eq!(rows[2]["refusal"]["code"], "route_receipt_unavailable");
    assert_eq!(rows[3]["binding"]["preset"], "astra-6-3-medium");
    drop(ws);
    host.stop().await?;
    let db = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
    db.read_with(|tx|{
        let policy:String=tx.query_row("SELECT policy FROM service_session_tools WHERE session=?",[child],|r|r.get(0))?;
        let row:Value=serde_json::from_str(&policy)?;
        assert_eq!(row["session"],child);
        assert_eq!(row["rules"],json!({"targets":["codex"],"codex_preset":preset}));
        for (k,v) in [("model",model),("reasoning_effort",effort)]{
            let value:String=tx.query_row("SELECT desired FROM service_options WHERE session=? AND name=? AND desired=initial",(child,k),|r|r.get(0))?;
            assert_eq!(value,json!(v).to_string());
        }
        Ok(())
    })
}

fn tool_refusal(answer: &Value) {
    assert_eq!(answer["state"], "error", "{answer}");
    assert_eq!(
        answer["error"],
        json!({"admission":"not_submitted","code":"tool_limit","message":r#"Check matrix_read({help:"actions"}) for the available operations and arguments."#}),
        "{answer}"
    );
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn session_tool_limits_refuse_at_the_gateway_even_after_editor_shutdown() -> Result<()> {
    for rules in [
        json!({"enabled":false}),
        json!({"targets":["antigravity"]}),
        json!({"self_calls":false}),
        json!({}),
    ] {
        let root = tempfile::tempdir()?;
        let cfg = config(root.path())?;
        let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
        v["agent_calls"] = json!({"mode":"tasks"});
        v["settings_agents"] = json!(true);
        v["session_tools"] = json!(true);
        fs::write(&cfg, v.to_string())?;
        let host = Process::start(&cfg).await?;
        let (key, enc) = enroll(&host, root.path()).await?;
        let mut ws = online(&host, &key, &enc).await?;
        api(&host, &create("n-a")).await?;
        let id = request(&mut ws, "n-a").await?;
        reply(&mut ws, id, "/worktrees/n-a", true).await?;
        let g = grant(&mut ws).await?;
        let start = workers::next(&mut ws, "ensure_session").await?;
        workers::ready(&mut ws, &start, "w").await?;
        let me = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
        let path = "/v1/session-tools";
        let change = |rules: Value| {
            json!({"session":"n-a","change":{"session":"n-a","provider":"codex","revision":0,"base":0,"rules":rules}}).to_string()
        };
        let token = admin(&cfg, "issue", "session", "n-a").await?;
        assert_eq!(
            host.request(
                path,
                Some(&change(json!({"enabled":false}))),
                &format!("Authorization: Bearer {token}\r\n")
            )
            .await?
            .0,
            403
        );
        for bad in [
            json!({"enabled":true}),
            json!({"per_turn":128}),
            json!({"self_calls":true}),
            json!({"targets":["claude-code"]}),
        ] {
            assert_eq!(host.request(path, Some(&change(bad)), &me).await?.0, 409);
        }
        assert_eq!(
            host.request(path, Some(&change(rules.clone())), &me)
                .await?
                .0,
            200
        );
        assert_eq!(
            host.request(path, Some(&change(json!({}))), &me).await?.0,
            409
        );
        let answer = ask(&mut ws, &g, invoke("calls.start", task())).await?;
        if rules == json!({}) {
            assert_eq!(answer["state"], "ok", "{answer}");
            host.stop().await?;
            continue;
        }
        tool_refusal(&answer);
        assert_eq!(
            ask(&mut ws, &g, invoke("calls.list", json!({}))).await?["value"]["calls"],
            json!([])
        );
        drop(ws);
        host.stop().await?;
        v["settings_agents"] = json!(false);
        v["session_tools"] = json!(false);
        fs::write(&cfg, v.to_string())?;
        let host = Process::start(&cfg).await?;
        let mut worker = snapshot(&start);
        worker["generation"] = start["session"]["generation"].clone();
        let mut ws = workers::inventory(&host, &key, &enc, worker).await?;
        let g = grant(&mut ws).await?;
        let mut again = invoke("calls.start", task());
        again["operation"] = json!("op2");
        tool_refusal(&ask(&mut ws, &g, again).await?);
        host.stop().await?;
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged session Pack"]
async fn agent_defaults_route_requires_proof_for_wider_limits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["agent_calls"] = json!({"mode":"tasks"});
    v["settings_agents"] = json!(true);
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    for (revision, limit, status, text) in [
        (0, 4, 200, "revision"),
        (1, 8, 428, "recent sign-in required"),
        (0, 8, 409, "stale settings"),
        (1, 4, 200, "revision"),
    ] {
        let row = json!({"provider":"codex","revision":revision,"settings":{"enabled":true,"targets":["codex"],"preferred":"auto","concurrent":1,"per_turn":limit}});
        let (code, reply) = host
            .request_method(
                "PUT",
                NAME,
                "/v1/settings/agent-defaults",
                Some(&row.to_string()),
                &headers,
            )
            .await?;
        ensure!(
            code == status && reply.contains(text),
            "revision {revision} limit {limit}: {code} {reply}"
        );
    }
    host.stop().await
}

pub(super) async fn start_memory_child(ws: &mut Socket, g: &Value) -> Result<String> {
    let a = ask(ws, g, invoke("calls.start", task())).await?;
    let child = a["value"]["child"].as_str().context("child")?.to_owned();
    Ok(child)
}
#[tasks::test]
#[ignore = "staged Pack"]
async fn preset_withdrawn_offer_and_agent() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    for field in [
        "settings_agents",
        "session_tools",
        "session_tiers",
        "session_options",
    ] {
        v[field] = json!(true);
    }
    v["agent_calls"] = json!({"mode":"tasks"});
    fs::write(&cfg, v.to_string())?;
    let open = || Journal::open(&root.path().join("ledger"), &root.path().join("witness"));
    let put = |rev: u64, preset: &str| {
        open()?.write_with(|tx|{
        tx.execute_batch("CREATE TABLE IF NOT EXISTS service_session_tools(session TEXT PRIMARY KEY, policy TEXT NOT NULL) STRICT;")?;
        tx.execute("INSERT OR REPLACE INTO service_session_tools VALUES('n-a',?)",[json!({"session":"n-a","provider":"codex","revision":rev,"base":0,"rules":{"targets":["codex"],"codex_preset":preset}}).to_string()])?;
        Ok(())
    })
    };
    put(1, "astra-6-3-medium")?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    workers::ready(&mut ws, &start, "w").await?;
    let me = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let token = admin(&cfg, "issue", "session", "n-a").await?;
    let bearer = format!("Authorization: Bearer {token}\r\n");
    let ch = |rev: u64, rules: Value| {
        json!({"session":"n-a","change":{"session":"n-a","provider":"codex","base":0,"revision":rev,"rules":rules}}).to_string()
    };
    let send = |body: String, who: String| {
        let host = &host;
        async move {
            Ok::<_, anyhow::Error>(
                host.request("/v1/session-tools", Some(&body), &who)
                    .await?
                    .0,
            )
        }
    };
    ensure!(send(ch(1, json!({"targets":["codex"]})), bearer).await? == 403);
    // a session file without a recent proof, 409 where a proof would not help
    for (status, rules) in [
        (428, json!({"targets":["codex"]})),
        (
            409,
            json!({"targets":["codex"],"codex_preset":"astra-6-3-max"}),
        ),
        (428, json!({})),
        (
            428,
            json!({"targets":["antigravity"],"antigravity_preset":"gemini-neon-high"}),
        ),
        (
            409,
            json!({"targets":["codex"],"codex_preset":"astra-6-3-medium","memory_tools":true}),
        ),
    ] {
        ensure!(
            send(ch(1, rules.clone()), me.clone()).await? == status,
            "changed {rules}"
        );
    }
    // narrowing with the same preset needs no proof
    ensure!(
        send(
            ch(
                1,
                json!({"targets":["codex"],"codex_preset":"astra-6-3-medium","per_turn":4})
            ),
            me.clone()
        )
        .await?
            == 200
    );
    host.child.kill().await?;
    drop(ws);
    // the offer is withdrawn: the child must not start with another model
    v["session_tiers"] = json!(false);
    fs::write(&cfg, v.to_string())?;
    host = Process::start(&cfg).await?;
    let mut ws = workers::inventory(&host, &key, &enc, {
        let mut worker = snapshot(&start);
        worker["generation"] = start["session"]["generation"].clone();
        worker
    })
    .await?;
    let g2 = grant(&mut ws).await?;
    let a = ask(&mut ws, &g2, invoke("calls.start", task())).await?;
    ensure!(a["state"] == "error", "{a}");
    assert_eq!(
        ask(&mut ws, &g2, invoke("calls.list", json!({}))).await?["value"]["calls"],
        json!([])
    );
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn call_model_agrees_on_receipt_and_worker_start() -> Result<()> {
    let medium = "astra-6-3-medium";
    let luna = "luna-6-low";
    for review in [true, false] {
        // Which preset wins is a_choice_of_the_session_wins_over_that_of_the_owner.
        for (global, local, explicit, expected) in [
            (Some(luna), None, false, luna),
            (Some(medium), Some(luna), true, luna),
        ] {
            call_model_case(review, global, local, explicit, expected)
                .await
                .with_context(|| format!("review={review} global={global:?} local={local:?}"))?;
        }
    }
    Ok(())
}

async fn call_model_case(
    review: bool,
    global: Option<&str>,
    local: Option<&str>,
    explicit: bool,
    expected: &str,
) -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    for field in [
        "settings_agents",
        "settings_integration",
        "session_tools",
        "session_tiers",
        "session_options",
        "review_routing",
    ] {
        v[field] = json!(true);
    }
    v["agent_calls"] = json!({"mode":"reviews"});
    fs::write(&cfg, v.to_string())?;
    let open = || Journal::open(&root.path().join("ledger"), &root.path().join("witness"));
    open()?.write_with(|tx|{
        tx.execute_batch("CREATE TABLE service_agent_defaults(owner TEXT NOT NULL,provider TEXT NOT NULL,policy BLOB NOT NULL,PRIMARY KEY(owner,provider)) STRICT;
            CREATE TABLE service_session_tools(session TEXT PRIMARY KEY, policy TEXT NOT NULL) STRICT;")?;
        let mut settings = json!({"targets":["codex"],"enabled":true,"preferred":"auto","per_turn":4,"concurrent":1});
        if let Some(pin)=global { settings["codex_preset"]=json!(pin); }
        let policy=json!({"provider":"codex","revision":1,"settings":settings});
        tx.execute("INSERT INTO service_agent_defaults VALUES('person','codex',?)",[serde_json::to_vec(&policy)?])?;
        let mut rules=json!({"targets":["codex"]});
        if let Some(pin)=local { rules["codex_preset"]=json!(pin); }
        tx.execute("INSERT INTO service_session_tools VALUES('n-a',?)",[json!({"session":"n-a","provider":"codex","revision":1,"base":1,"rules":rules}).to_string()])?;
        Ok(())
    })?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let g = grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    workers::ready(&mut ws, &start, "w").await?;
    let mut args = if review {
        json!({"provider":"codex","title":"diff","purpose":"review","text":"check","base":"a".repeat(40),"commit":"b".repeat(40)})
    } else {
        task()
    };
    if explicit {
        args["preset"] = json!(if expected == "luna-6-low" {
            "astra-6-3-medium"
        } else {
            "luna-6-low"
        });
        let denied = ask(&mut ws, &g, invoke("calls.start", args.clone())).await?;
        ensure!(
            denied["error"]["admission"] == "not_submitted"
                && denied["error"]["message"]
                    .as_str()
                    .is_some_and(|s| s.contains(expected)),
            "{denied}"
        );
        args["preset"] = json!(expected);
    }
    // What capabilities names beforehand is what the call then gets.
    let caps = observation(&mut ws, &g, "calls.capabilities", json!({})).await?["value"].clone();
    let route = if review { "routine" } else { "analysis" };
    assert_eq!(
        caps["auto_routing"][route],
        json!([{"provider":"codex","preset":expected}]),
        "{caps}"
    );
    let codex = &caps["providers"][0];
    assert!(
        codex["presets"]
            .as_array()
            .is_some_and(|all| all.iter().any(|p| p["id"] == expected))
    );
    assert_eq!(caps["providers"][1]["reason"], "policy_denied", "{caps}");
    assert_eq!(
        caps["quota"]["accounts"][0]["status"], "unavailable",
        "{caps}"
    );
    assert_eq!(caps["round_budgets"]["high_per_task"], 3);
    let frame = json!({"type":"event","event":{"event":"managed_call","request_id":"ask","grant":g,"action":invoke("calls.start",args)}});
    ws.send(Message::Text(frame.to_string().into())).await?;
    let mut prepared = None;
    let result = loop {
        let text = awaited(ws.next()).await.context("closed")??;
        let v: Value = serde_json::from_str(text.to_text()?)?;
        let cmd = &v["command"];
        match cmd["command"].as_str() {
            Some("adapter_request") => prepared = Some(cmd["request_id"].clone()),
            Some("managed_call_reply") => break cmd["response"].clone(),
            _ => {}
        }
    };
    ensure!(result["state"] == "ok", "{result}");
    let child = result["value"]["child"].as_str().context("no child")?;
    let checkout = match prepared {
        Some(id) => id,
        None => request(&mut ws, child).await?,
    };
    reply(&mut ws, checkout, &format!("/worktrees/{child}"), true).await?;
    let started = workers::next(&mut ws, "ensure_session").await?;
    ensure!(started["session"]["session_id"] == child);
    drop(ws);
    host.stop().await?;
    let (model, effort) = if expected == "luna-6-low" {
        ("gpt-6-luna", "low")
    } else {
        ("gpt-6.3-astra", "medium")
    };
    open()?.read_with(|tx| {
        let policy: String = tx.query_row(
            "SELECT policy FROM service_session_tools WHERE session=?",
            [child],
            |r| r.get(0),
        )?;
        let row: Value = serde_json::from_str(&policy)?;
        ensure!(row["rules"]["codex_preset"] == expected, "{row}");
        assert_eq!(
            tx.query_row(
                "SELECT preset FROM agent_call_models WHERE session=?",
                [child],
                |r| r.get::<_, String>(0)
            )?,
            expected
        );
        for (k, want) in [("model", model), ("reasoning_effort", effort)] {
            let (initial, desired): (String, String) = tx.query_row(
                "SELECT initial,desired FROM service_options WHERE session=? AND name=?",
                (child, k),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            ensure!(
                initial == serde_json::to_string(want)?
                    && desired == initial
                    && started["session"]["initial_config_preferences"][k] == want,
                "saved {row}, initial {initial}, desired {desired}, start {}",
                started["session"]["initial_config_preferences"]
            );
        }
        Ok(())
    })
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn docs_present_uses_only_the_granted_checkout_and_one_durable_card() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["agent_calls"] = json!({"mode":"tasks"});
    data["file_view"] = json!(["fixture"]);
    data["message_pins"] = json!(true);
    fs::write(&cfg, data.to_string())?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let g = grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    workers::ready(&mut ws, &start, "w").await?;
    let help=ask(&mut ws,&g,json!({"kind":"agent_read","language":"js","code":r#"return await cowboy.api.help("docs");"#})).await?;
    assert!(
        help["value"]["types"]
            .as_str()
            .unwrap()
            .contains("workspace_file")
    );
    assert!(
        help["value"]["types"]
            .as_str()
            .unwrap()
            .contains("vasco_spec")
    );
    let action = invoke(
        "docs.present",
        json!({"source":{"kind":"workspace_file","path":"notes/a.md"},"title":"Plan","summary":"Review","request_feedback":true}),
    );
    for path in ["/other", "../n-b/x", "a/../b", "a\\b"] {
        let mut bad = action.clone();
        bad["arguments"]["source"]["path"] = json!(path);
        assert_eq!(ask(&mut ws, &g, bad).await?["state"], "error");
    }
    let mut other = action.clone();
    other["arguments"]["session"] = json!("n-b");
    assert_eq!(ask(&mut ws, &g, other).await?["state"], "error");
    let present = |a: &Value| {
        Message::Text(json!({"type":"event","event":{"event":"managed_call","request_id":"doc","grant":g,"action":a}}).to_string().into())
    };
    let payload = json!({"type":"file","root":"/worktrees/n-a","path":"notes/a.md","offset":0});
    ws.send(present(&action)).await?;
    let id = files::asked_for(&mut ws, payload.clone()).await?;
    files::answer(
        &mut ws,
        &id,
        false,
        json!("a file named like a secret stays closed"),
    )
    .await?;
    assert_eq!(control(&mut ws).await?["response"]["state"], "error");
    let second = json!({"type":"file","root":"/worktrees/n-a","path":"notes/a.md","offset":2,"revision":"v1"});
    for revision in ["changed", "v1"] {
        ws.send(present(&action)).await?;
        let id = files::asked_for(&mut ws, payload.clone()).await?;
        files::answer(
            &mut ws,
            &id,
            true,
            json!({"size":6,"revision":"v1","text":"# ","next":2}),
        )
        .await?;
        let id = files::asked_for(&mut ws, second.clone()).await?;
        files::answer(
            &mut ws,
            &id,
            true,
            json!({"size":6,"revision":revision,"text":"Plan"}),
        )
        .await?;
        if revision == "changed" {
            assert_eq!(control(&mut ws).await?["response"]["state"], "error");
        }
    }
    let done = control(&mut ws).await?["response"].clone();
    assert_eq!(done["state"], "ok", "{done}");
    let pin = &done["value"]["doc_id"];
    assert!(pin.as_str().unwrap().starts_with("n-pin-"));
    let list = observation(&mut ws, &g, "docs.list", json!({})).await?;
    assert_eq!(list["value"]["docs"][0]["id"], *pin, "{list}");
    // A Machine that does not show the file leaves the snapshot.
    let reading = json!({"kind":"agent_invoke","action":"docs.read","arguments":{"doc_id":pin,"offset":2,"chars":2}});
    for (why, state) in [
        ("a file named like a secret stays closed", "unavailable"),
        ("no such file here", "removed"),
    ] {
        ws.send(present(&reading)).await?;
        let id = files::asked_for(&mut ws, payload.clone()).await?;
        files::answer(&mut ws, &id, false, json!(why)).await?;
        let doc = control(&mut ws).await?["response"]["value"].clone();
        assert_eq!(doc["state"], state, "{doc}");
        assert_eq!(doc["text"], "Pl", "{doc}");
        assert_eq!(doc["range"]["next"], 4);
    }
    for (args, code) in [
        (
            json!({"doc_id":pin,"session":"n-other"}),
            "invalid_argument",
        ),
        (json!({"doc_id":"missing"}), "not_found"),
    ] {
        let a = observation(&mut ws, &g, "docs.read", args).await?;
        assert_eq!(a["error"]["code"], code, "{a}");
    }

    assert_eq!(ask(&mut ws, &g, action.clone()).await?, done);
    let mut conflict = action.clone();
    conflict["arguments"]["title"] = json!("Changed");
    assert_eq!(ask(&mut ws, &g, conflict).await?["state"], "error");
    let receipt = json!({"kind":"agent_invoke","action":"receipts.get","arguments":{"domain":"docs","operation":"op"}});
    assert_eq!(ask(&mut ws, &g, receipt).await?["value"]["result"], done);
    host.child.kill().await?;
    let host = Process::start(&cfg).await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, page) = host
        .request("/v1/transcript", Some(r#"{"session":"n-a"}"#), &headers)
        .await?;
    assert_eq!(status, 200, "{page}");
    let page: Value = serde_json::from_str(&page)?;
    let cards: Vec<_> = page["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e.get("card"))
        .collect();
    assert_eq!(cards.len(), 1, "{page}");
    assert_eq!(cards[0]["id"], *pin);
    assert_eq!(cards[0]["session"], "n-a");
    assert_eq!(cards[0]["presentation"]["path"], "notes/a.md");
    let q = json!({"id":pin}).to_string();
    let (status, detail) = host.request("/v1/pins/read", Some(&q), &headers).await?;
    assert_eq!(status, 200, "{detail}");
    assert_eq!(serde_json::from_str::<Value>(&detail)?["text"], "# Plan");
    assert_eq!(
        host.request("/v1/pins/remove", Some(&q), &headers).await?.0,
        200
    );
    assert_ne!(
        host.request("/v1/pins/read", Some(&q), &headers).await?.0,
        200
    );
    let (_, page) = host
        .request("/v1/transcript", Some(r#"{"session":"n-a"}"#), &headers)
        .await?;
    let after: Value = serde_json::from_str(&page)?;
    assert!(
        after["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e.get("card").is_none())
    );
    assert!(!page.contains("notes/a.md"));
    Ok(())
}

#[path = "call_placement.rs"]
mod call_placement;
#[path = "images.rs"]
mod images;

#[tasks::test]
#[ignore = "staged Pack"]
async fn managed_calls_use_the_grant_and_one_receipt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = parent(root.path(), "reviews").await?;
    let card = help(&mut ws, &g, "review.start").await?;
    assert!(card["value"]["types"].as_str().unwrap().contains("design?"));
    let read =
        |action: &str, args: Value| json!({"kind":"agent_invoke","action":action,"arguments":args});
    let caps = ask(&mut ws, &g, read("calls.capabilities", json!({}))).await?;
    assert_eq!(caps["value"]["max_per_turn"], 32, "{caps}");
    let mut ids = vec![];
    for (i, purpose) in ["analysis", "review", "design_review", "analysis"]
        .into_iter()
        .enumerate()
    {
        let mut q = invoke(
            "calls.start",
            json!({"purpose":purpose,"instruction":format!("{i}{}", "x".repeat(if i==0{131071}else{9000})),"provider":"codex"}),
        );
        q["operation"] = json!(format!("a{i}"));
        let reply = ask(&mut ws, &g, q.clone()).await?;
        if i == 3 {
            assert_eq!(reply["error"]["code"], "concurrency_limit", "{reply}");
            break;
        }
        assert_eq!(reply["value"]["purpose"], purpose, "{reply}");
        let id = reply["value"]["call_id"].clone();
        assert!(id.is_string());
        assert_eq!(ask(&mut ws, &g, q).await?, reply);
        for request in [
            read("calls.inspect", json!({"call_id":id})),
            read("calls.observe", json!({"request_id":format!("a{i}")})),
            read("calls.wait", json!({"call_id":id,"timeout_ms":0})),
        ] {
            assert_eq!(ask(&mut ws, &g, request).await?["value"]["call_id"], id);
        }
        let pending = ask(&mut ws, &g, read("calls.result", json!({"call_id":id}))).await?;
        assert_eq!(pending["error"]["code"], "not_ready", "{pending}");
        ids.push(id);
    }
    let page = ask(&mut ws, &g, read("calls.list", json!({"limit":2}))).await?;
    assert_eq!(page["value"]["next_before"], ids[1]);
    let page = ask(&mut ws, &g, read("calls.list", json!({"before":ids[1]}))).await?;
    assert_eq!(page["value"]["calls"][0]["call_id"], ids[0]);
    assert_eq!(
        ask(
            &mut ws,
            &g,
            read("calls.inspect", json!({"call_id":ids[0],"session":"n-b"}))
        )
        .await?["state"],
        "error"
    );
    assert_eq!(
        ask(
            &mut ws,
            &g,
            invoke("calls.cancel", json!({"call_id":ids[0]}))
        )
        .await?["error"]["code"],
        "operation_must_be_call_id"
    );
    drop(ws);
    host.stop().await?;
    Journal::open(&root.path().join("ledger"),&root.path().join("witness"))?.read_with(|tx|{
        let count:u64=tx.query_row("SELECT count(*) FROM agent_calls WHERE caller='n-a'",[],|r|r.get(0))?;
        assert_eq!(count,3);
        let (body,mode):(Vec<u8>,String)=tx.query_row("SELECT p.body,m.desired FROM agent_calls c JOIN service_prompt_more p ON p.session=c.child AND p.id='command:'||c.prompt JOIN service_modes m ON m.session=c.child WHERE c.call=?",[ids[0].as_str().unwrap()],|r|Ok((r.get(0)?,r.get(1)?)))?;
        assert_eq!(serde_json::from_slice::<Value>(&body)?["text"],format!("0{}","x".repeat(131071)));
        assert_eq!(mode,r#""read-only""#);
        Ok(())
    })
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn docs_present_vasco_by_id_and_path() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["agent_calls"] = json!({"mode":"tasks"});
    data["file_view"] = json!(["fixture"]);
    data["message_pins"] = json!(true);
    fs::write(&cfg, data.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let g = grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    let present = |a: &Value| {
        Message::Text(json!({"type":"event","event":{"event":"managed_call","request_id":"spec","grant":g,"action":a}}).to_string().into())
    };
    let path = "specs/changes/chg-01abcd-example/spec.md";
    let file = json!({"type":"file","root":"/worktrees/n-a","path":path,"offset":0});
    let tree = json!({"type":"tree","root":"/worktrees/n-a","path":"specs/changes"});
    let mut action = invoke(
        "docs.present",
        json!({"source":{"kind":"vasco_spec","change_id":"chg-01abcd"},"request_feedback":true}),
    );
    let mut wrong = action.clone();
    wrong["arguments"]["source"]["path"] = json!("specs/changes/chg-01abce-other/spec.md");
    assert_eq!(
        ask(&mut ws, &g, wrong).await?["error"]["message"],
        "Vasco path and change ID do not match"
    );
    for count in [0, 2, 1] {
        ws.send(present(&action)).await?;
        let id = files::asked_for(&mut ws, tree.clone()).await?;
        let entries = [
            json!({"name":"chg-01abcd-example","directory":true}),
            json!({"name":"chg-01abcd-other","directory":true}),
        ];
        files::answer(
            &mut ws,
            &id,
            true,
            json!({"entries":&entries[..count],"truncated":false}),
        )
        .await?;
        if count != 1 {
            let err = control(&mut ws).await?;
            assert_eq!(
                err["response"]["error"]["code"],
                if count == 0 {
                    "not_found"
                } else {
                    "revision_conflict"
                },
                "{err}"
            );
        }
    }
    for direct in [false, true] {
        if direct {
            action["operation"] = json!("path");
            action["arguments"]["source"] = json!({"kind":"vasco_spec","path":path});
            ws.send(present(&action)).await?;
        }
        let id = files::asked_for(&mut ws, file.clone()).await?;
        files::answer(
            &mut ws,
            &id,
            true,
            json!({"size":6,"revision":"v1","text":"# Spec"}),
        )
        .await?;
        let done = control(&mut ws).await?["response"].clone();
        assert_eq!(done["state"], "ok", "{done}");
        assert_eq!(ask(&mut ws, &g, action.clone()).await?, done);
        let receipt = json!({"kind":"agent_invoke","action":"receipts.get","arguments":{"domain":"docs","operation":action["operation"]}});
        assert_eq!(ask(&mut ws, &g, receipt).await?["value"]["result"], done);
    }
    let list = observation(&mut ws, &g, "docs.list", json!({})).await?["value"].clone();
    assert_eq!(list["active_spec_id"], "chg-01abcd", "{list}");
    assert_eq!(list["docs"][0]["source_kind"], "vasco_spec");
    let pin = list["docs"][0]["id"].clone();

    // A message can be presented while its turn still runs.
    let said = |id: &str, text: &str| json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","messageId":id,"content":{"type":"text","text":text}}});
    for (seq, body) in [
        (
            2,
            json!({"event":"turn_started","command_id":prompt["command_id"],"turn_id":prompt["command_id"]}),
        ),
        (3, said("before", "No.")),
        (4, said("plan", "# The pl")),
        (
            5,
            json!({"event":"update","update":{"sessionUpdate":"usage_update","used":1,"size":2}}),
        ),
        (6, said("plan", "an\nDo it.")),
        (7, said("after", "Yes.")),
    ] {
        event(&mut ws, seq, body).await?;
    }
    action["operation"] = json!("message");
    action["arguments"]["source"] = json!({"kind":"session_message","message_id":"plan"});
    let done = ask(&mut ws, &g, action.clone()).await?;
    assert_eq!(done["state"], "ok", "{done}");
    let read = json!({"doc_id":done["value"]["doc_id"],"chars":4000});
    let read = observation(&mut ws, &g, "docs.read", read).await?["value"].clone();
    assert_eq!(read["text"], "# The plan\nDo it.", "{read}");
    assert_eq!(read["state"], "live");
    assert_eq!(read["doc"]["title"], "The plan");
    assert_eq!(read["doc"]["message_id"], "plan");
    action["operation"] = json!("missing");
    action["arguments"]["source"]["message_id"] = json!("pla");
    assert_eq!(
        ask(&mut ws, &g, action.clone()).await?["error"]["code"],
        "not_found"
    );

    // The next version keeps the document, its first card and both receipts.
    action["operation"] = json!("update");
    action["arguments"] = json!({"source":{"kind":"resource","uri":"specs/changes/chg-01abcd-example"},"update_doc_id":pin});
    let mut foreign = action.clone();
    foreign["arguments"]["update_doc_id"] = json!("n-pin-0");
    assert_eq!(
        ask(&mut ws, &g, foreign).await?["error"]["code"],
        "not_found"
    );
    ws.send(present(&action)).await?;
    let id = files::asked_for(&mut ws, file.clone()).await?;
    let second = json!({"size":8,"revision":"v2","text":"# Spec 2"});
    files::answer(&mut ws, &id, true, second).await?;
    let done = control(&mut ws).await?["response"].clone();
    assert_eq!(done["value"]["doc_id"], pin, "{done}");
    let receipt = json!({"kind":"agent_invoke","action":"receipts.get","arguments":{"domain":"docs","operation":"path"}});
    assert_eq!(ask(&mut ws, &g, receipt).await?["value"]["doc_id"], pin);
    ws.send(present(
        &json!({"kind":"agent_invoke","action":"docs.read","arguments":{"doc_id":pin}}),
    ))
    .await?;
    let id = files::asked_for(&mut ws, file.clone()).await?;
    let third = json!({"size":8,"revision":"v3","text":"# Spec 3"});
    files::answer(&mut ws, &id, true, third).await?;
    let id = files::asked_for(&mut ws, json!({"type":"log","root":"/worktrees/n-a"})).await?;
    let head = "a".repeat(40);
    let log = json!({"commits":[],"head":head,"branch":"topic","truncated":false});
    files::answer(&mut ws, &id, true, log).await?;
    let read = control(&mut ws).await?["response"]["value"].clone();
    assert_eq!(read["text"], "# Spec 3", "{read}");
    assert_eq!(read["disk_changed"], true);
    assert_eq!(
        read["provenance"],
        json!({"machine_id":"fixture","branch":"topic","head_sha":head})
    );
    assert_eq!(
        read["doc"]["previous_snapshot_sha"],
        list["docs"][0]["snapshot_sha"]
    );
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (_, page) = host
        .request("/v1/transcript", Some(r#"{"session":"n-a"}"#), &headers)
        .await?;
    let page: Value = serde_json::from_str(&page)?;
    let cards: Vec<_> = page["events"]
        .as_array()
        .context("events")?
        .iter()
        .filter(|e| e["card"]["id"] == pin)
        .collect();
    assert_eq!(cards.len(), 2, "{page}");
    assert!(cards.iter().all(|e| e["card"]["first"] == e["position"]));
    host.stop().await
}

async fn observation(ws: &mut Socket, g: &Value, action: &str, arguments: Value) -> Result<Value> {
    ask(
        ws,
        g,
        json!({"kind":"agent_invoke","action":action,"arguments":arguments}),
    )
    .await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn background_commands_require_split_antigravity() -> Result<()> {
    // The old fallback exists only for split Antigravity. The relay rejects
    // that provider, and a native grant must not turn into a shell grant.
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = parent(root.path(), "reviews").await?;
    let index = help(&mut ws, &g, "index").await?["value"].take();
    for key in ["help", "actions", "read"] {
        for name in index[key].as_array().unwrap() {
            assert_ne!(name.as_str().unwrap().split('.').next(), Some("commands"));
        }
    }
    for reply in [
        help(&mut ws, &g, "commands").await?,
        help(&mut ws, &g, "calls,commands.read").await?,
        help(&mut ws, &g, "actions.commands.start").await?,
        ask(
            &mut ws,
            &g,
            invoke("commands.start", json!({"command":"true"})),
        )
        .await?,
    ] {
        assert_eq!(
            reply["error"]["code"], "native_background_preferred",
            "{reply}"
        );
        assert_eq!(
            reply["error"]["message"],
            "Use your native exec_command tool (poll it with write_stdin) for background shell commands."
        );
        assert_eq!(reply["error"]["admission"], "not_submitted");
    }
    for (operation, code) in [
        (None, "invalid_operation"),
        (Some("sa-test"), "reserved_operation_prefix"),
    ] {
        let request = json!({"kind":"agent_invoke","action":"commands.start","arguments":{"command":"true"},"operation":operation});
        assert_eq!(ask(&mut ws, &g, request).await?["error"]["code"], code);
    }
    for request in [
        invoke("commands.stop", json!({"command_id":"cmd-1"})),
        json!({"kind":"agent_invoke","action":"commands.read","arguments":{"command_id":"cmd-1","wait_ms":1}}),
    ] {
        let reply = ask(&mut ws, &g, request).await?;
        assert_eq!(reply["error"]["code"], "capability_disabled", "{reply}");
        assert_eq!(reply["error"]["admission"], "not_submitted");
    }
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn g3_machines() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (_host, mut ws, g) = parent(root.path(), "tasks").await?;
    let load = json!({"type":"event","event":{"event":"host_resources","observed_at_ms":7,"resources":{
        "memory_total_bytes":8,"memory_available_bytes":5,"swap_total_bytes":0,"swap_free_bytes":0,
        "load_1m_milli":250,"cpu_count":2,"disk_total_bytes":9,"disk_available_bytes":3,"uptime_seconds":1}}});
    ws.send(Message::Text(load.to_string().into())).await?;
    let list = observation(&mut ws, &g, "machines.list", json!({"limit":1})).await?;
    let first = &list["value"]["machines"][0];
    assert_eq!(first["connected"], true, "{list}");
    assert_eq!(first["health"]["state"], "ready", "{list}");
    let seen = ["load_1m_milli", "observed_at_ms"].map(|key| first["resources"][key].clone());
    assert_eq!(seen, [json!(250), json!(7)], "{list}");
    let id = &list["value"]["machines"][0]["id"];
    let read = observation(
        &mut ws,
        &g,
        "machines.read",
        json!({"id":id,"section":"workspaces","describe":false}),
    )
    .await?;
    assert_eq!(read["value"]["page"]["kind"], "array", "{read}");
    assert!(!read.to_string().contains("canonical_path"));
    assert_eq!(
        observation(&mut ws, &g, "machines.list", json!({"after":id})).await?["value"]["machines"],
        json!([])
    );
    assert_eq!(
        observation(&mut ws, &g, "machines.list", json!({"limit":101})).await?["error"]["code"],
        "invalid_argument"
    );
    assert_eq!(
        observation(
            &mut ws,
            &g,
            "machines.read",
            json!({"id":id,"section":"keys"})
        )
        .await?["error"]["code"],
        "invalid_argument"
    );
    assert_eq!(
        observation(&mut ws, &g, "machines.read", json!({"id":"other"})).await?["error"]["code"],
        "not_found"
    );
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn g3_accounts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (_host, mut ws, g) = parent(root.path(), "tasks").await?;
    let list = observation(&mut ws, &g, "accounts.list", json!({})).await?;
    let a = &list["value"]["registry"]["accounts"][0];
    assert_eq!(a["provider_id"], "codex", "{list}");
    assert_eq!(a.as_object().unwrap().len(), 5);
    for field in ["id", "label", "provider_id", "enabled", "revoking"] {
        assert!(a.get(field).is_some())
    }
    let usage = observation(&mut ws, &g, "accounts.usage", json!({"account_id":a["id"]})).await?;
    assert_eq!(
        usage["value"],
        json!({"account_id":a["id"],"provider_id":"codex","refreshing":false})
    );
    assert_eq!(
        observation(&mut ws, &g, "accounts.list", json!({"owner":"other"})).await?["error"]["code"],
        "invalid_argument"
    );
    assert_eq!(
        observation(&mut ws, &g, "accounts.usage", json!({"account_id":"other"})).await?["error"]["code"],
        "account_unavailable"
    );
    assert_eq!(
        observation(&mut ws, &g, "accounts.logins", json!({})).await?["error"]["code"],
        "invalid_argument"
    );
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn g3_models() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (_host, mut ws, g) = parent(root.path(), "tasks").await?;
    let result=observation(&mut ws,&g,"models.resolve",json!({"intents":[{"role":"analyst","provider":"codex"},{"role":"reviewer"},{"role":"analyst","provider":"claude-code"}]})).await?;
    let rows = &result["value"]["resolutions"];
    assert_eq!(rows.as_array().map(Vec::len), Some(3), "{result}");
    assert!(rows[1]["binding"].is_null() && rows[1]["refusal"].is_object());
    assert!(rows[2]["binding"].is_null() && rows[2]["refusal"].is_object());
    for intents in [
        json!([]),
        json!(vec![json!({"role":"reviewer"}); 17]),
        json!([{"role":"analyst","owner":"other"}]),
    ] {
        assert_eq!(
            observation(&mut ws, &g, "models.resolve", json!({"intents":intents})).await?["error"]
                ["code"],
            "invalid_argument"
        );
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn g3_configuration() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (_host, mut ws, g) = parent(root.path(), "tasks").await?;
    for scope in ["service", "session", "tools", "mcp"] {
        let a = observation(
            &mut ws,
            &g,
            "configuration.read",
            json!({"scope":scope,"describe":false}),
        )
        .await?;
        assert!(
            a["value"]["revision"]
                .as_str()
                .is_some_and(|v| v.starts_with("sha256:")),
            "{a}"
        );
        if scope == "session" {
            assert_eq!(a["value"]["page"]["data"]["session_id"], "n-a");
        }
        if scope == "service" {
            assert!(a["value"]["page"]["data"].get("signin").is_none());
        }
    }
    for (scope, error) in [("session", "not_found"), ("service", "invalid_argument")] {
        let a = observation(
            &mut ws,
            &g,
            "configuration.read",
            json!({"scope":scope,"session_id":"missing"}),
        )
        .await?;
        assert_eq!(a["error"]["code"], error, "{a}");
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn widget_decision_and_receipt_survive_return() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut host, mut ws, g) = parent(root.path(), "tasks").await?;
    let q = invoke(
        "widgets.publish",
        json!({"widget_id":"q","document":{"schema":"cowboy.widget/1","title":"Cleanup","root":{"type":"button","id":"yes","label":"Approve","action":{"kind":"prompt"}}}}),
    );
    let r = ask(&mut ws, &g, q.clone()).await?;
    assert_eq!(r["value"]["handle"], "w1", "{r}");
    assert_eq!(ask(&mut ws, &g, q).await?, r);
    let list = observation(&mut ws, &g, "widgets.list", json!({})).await?;
    assert_eq!(list["value"]["widgets"][0]["widget_id"], "q", "{list}");
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let path = "/v1/widgets/n-a/q/interactions";
    let mut req = json!({"node_id":"yes","revision":1,"values":[]});
    let (code, body) = host.request(path, Some(&req.to_string()), &headers).await?;
    assert_eq!(code, 200, "{body}");
    let preview: Value = serde_json::from_str(&body)?;
    req["message_sha256"] = json!("wrong");
    assert_eq!(
        host.request(path, Some(&req.to_string()), &headers)
            .await?
            .0,
        409
    );
    req["message_sha256"] = preview["message_sha256"].clone();
    let sent = host.request(path, Some(&req.to_string()), &headers).await?;
    assert_eq!(sent.0, 200, "{sent:?}");
    assert_eq!(
        sent,
        host.request(path, Some(&req.to_string()), &headers).await?
    );
    let read = observation(&mut ws, &g, "widgets.read", json!({"widget_id":"q"})).await?;
    assert_eq!(
        read["value"]["interactions"][0]["message"], preview["message"],
        "{read}"
    );
    assert_eq!(read["value"]["state_version"], 2);
    let mut update = invoke(
        "widgets.update",
        json!({"widget_id":"q","expected_revision":1,"change":{"type":"close"}}),
    );
    update["operation"] = json!("close");
    assert_eq!(ask(&mut ws, &g, update).await?["value"]["closed"], true);
    assert_eq!(
        host.request(path, Some(&req.to_string()), &headers)
            .await?
            .0,
        409
    );
    if let Some(bin) = std::env::var_os("READ_WIDGETS") {
        host.child.kill().await?;
        for (old, new) in [
            ("witness", "generation"),
            ("witness.lock", "generation.lock"),
        ] {
            fs::copy(root.path().join(old), root.path().join(new))?;
        }
        ensure!(
            std::process::Command::new(bin)
                .arg("--check-return")
                .arg(root.path())
                .status()?
                .success(),
            "reader refused"
        );
        return Ok(());
    }
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn widget_image_from_a_file_of_the_worktree() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["agent_calls"] = json!({"mode":"tasks"});
    data["agent_widgets"] = json!(true);
    data["file_view"] = json!(["fixture"]);
    fs::write(&cfg, data.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let g = grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    workers::ready(&mut ws, &start, "w").await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    // An image of the worktree: the Machine sends it, and a retry asks nothing.
    let doc = json!({"schema":"cowboy.widget/1","title":"Shot","root":{"type":"gallery","images":[
        {"alt":"a","src":{"kind":"file","path":"out/a.png"}},
        {"alt":"b","src":{"kind":"file","path":"/elsewhere/b.png"}}]}});
    let mut shot = invoke(
        "widgets.publish",
        json!({"widget_id":"shot","document":doc}),
    );
    let send = |a: &Value| {
        Message::Text(json!({"type":"event","event":{"event":"managed_call","request_id":"shot","grant":g,"action":a}}).to_string().into())
    };
    for operation in ["outside", "inside"] {
        shot["operation"] = json!(operation);
        ws.send(send(&shot)).await?;
        let mut view = json!({"type":"file","root":"/worktrees/n-a","path":"out/a.png","offset":0});
        for (text, next) in [("YWJj", json!(3)), ("ZGVm", Value::Null)] {
            let id = files::asked_for(&mut ws, view.clone()).await?;
            let mut part = json!({"size":6,"revision":"v1","media":"image/png","text":text});
            if next == 3 {
                part["next"] = next;
            }
            files::answer(&mut ws, &id, true, part).await?;
            view["offset"] = json!(3);
            view["revision"] = json!("v1");
        }
        let said = control(&mut ws).await?["response"].take();
        if operation == "outside" {
            assert_eq!(said["error"]["path"], "root.images[1].src.path", "{said}");
            shot["arguments"]["document"]["root"]["images"]
                .as_array_mut()
                .context("images")?
                .pop();
        } else {
            assert_eq!(said["state"], "ok", "{said}");
            assert_eq!(ask(&mut ws, &g, shot.clone()).await?, said);
        }
    }
    let read = observation(&mut ws, &g, "widgets.read", json!({"widget_id":"shot"})).await?;
    let resolved: Value =
        serde_json::from_str(read["value"]["document"].as_str().context("no document")?)?;
    let url = resolved["root"]["images"][0]["src"]["url"]
        .as_str()
        .context("not stored")?
        .replace("/api/artifacts/", "/v1/images/");
    assert_eq!(
        host.request(&url, None, &headers).await?,
        (200, "abcdef".to_string())
    );
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn widget_image_from_message_and_later_tool_result() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut host, mut ws, g, _, _, _, _, prompt) = setup(root.path(), "tasks").await?;
    let id = &prompt["command_id"];
    event(
        &mut ws,
        2,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
    .await?;
    for (seq, update) in [
        (
            3,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"image","mimeType":"image/png","data":"YWJj"}}),
        ),
        (
            4,
            json!({"sessionUpdate":"tool_call","toolCallId":"t","title":"Read"}),
        ),
        (
            5,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t","content":[{"type":"content","content":{"type":"image","source":{"media_type":"image/jpeg","data":"ZGVm"}}}]}),
        ),
    ] {
        event(&mut ws, seq, json!({"event":"update","update":update})).await?
    }
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let page = awaited(async {
        loop {
            let (_, raw) = host
                .request("/v1/transcript", Some(r#"{"session":"n-a"}"#), &headers)
                .await?;
            if raw.contains("tool_call_update") {
                break serde_json::from_str::<Value>(&raw).map_err(anyhow::Error::from);
            }
            clock::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    let pos = |needle: &str| {
        page["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["frame"].as_str().unwrap().contains(needle))
            .unwrap()["position"]
            .clone()
    };
    let image = |seq: Value| json!({"type":"image","alt":"view","src":{"kind":"event","seq":seq}});
    let doc = json!({"schema":"cowboy.widget/1","title":"Proof","root":{"type":"stack","children":[image(pos("agent_message_chunk")),image(pos("tool_call"))]}});
    let publish = ask(
        &mut ws,
        &g,
        invoke("widgets.publish", json!({"widget_id":"art","document":doc})),
    )
    .await?;
    assert_eq!(publish["state"], "ok", "{publish}");
    let read = observation(&mut ws, &g, "widgets.read", json!({"widget_id":"art"})).await?;
    let resolved: Value =
        serde_json::from_str(read["value"]["document"].as_str().context("no document")?)?;
    for (i, expected) in ["abc", "def"].iter().enumerate() {
        let url = resolved["root"]["children"][i]["src"]["url"]
            .as_str()
            .context("not stored")?
            .replace("/api/artifacts/", "/v1/images/");
        assert_ne!(host.request(&url, None, "").await?.0, 200);
        assert_eq!(
            host.request(&url, None, &headers).await?,
            (200, expected.to_string())
        );
    }
    if let Some(bin) = std::env::var_os("READ_IMAGES") {
        host.child.kill().await?;
        for (old, new) in [
            ("witness", "generation"),
            ("witness.lock", "generation.lock"),
        ] {
            fs::copy(root.path().join(old), root.path().join(new))?;
        }
        ensure!(
            std::process::Command::new(bin)
                .arg("--check-return")
                .arg(root.path())
                .status()?
                .success(),
            "reader refused"
        );
        return Ok(());
    }
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn managed_call_cannot_be_forked() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g, ..) = setup_with(root.path(), "tasks", false, true).await?;
    let call = ask(&mut ws, &g, invoke("calls.start", task())).await?;
    assert_eq!(call["state"], "ok", "{call}");
    let mut q =
        json!({"tag":"fork","source":call["value"]["child"],"operation":"copy","session":"n-copy"});
    for target in [false, true] {
        if target {
            q["target"] =
                json!({"linked":true,"project":"demo","provider":"codex","account":"fixture"})
        }
        let error = format!("{:?}", api(&host, &q).await.unwrap_err());
        ensure!(error.contains("A managed call cannot be forked"), "{error}");
    }
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn long_gateway_wait_returns_the_running_child_instead_of_unknown() -> Result<()> {
    wait_for_running_child(false).await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn shutdown_answers_a_pending_wait_before_closing_the_line() -> Result<()> {
    wait_for_running_child(true).await
}

async fn wait_for_running_child(stopping: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, grant) = parent(root.path(), "tasks").await?;
    let started = ask(&mut ws, &grant, invoke("calls.start", task())).await?;
    let id = started["value"]["call"].as_str().context("missing call")?;
    let action = invoke("calls.wait", json!({"call_id":id,"timeout_ms":50000}));
    let frame = json!({"type":"event","event":{"event":"managed_call","request_id":"wait","grant":grant,"action":action}});
    ws.send(Message::Text(frame.to_string().into())).await?;
    let (limit, claim) = if stopping {
        (6, "the stop answers, not the end of the wait after 7 s")
    } else {
        (
            10,
            "one wait ends after 7 s, not after the 50 s it asked for",
        )
    };
    let answer = within(Duration::from_secs(limit), claim, async {
        loop {
            let text = ws.next().await.context("closed")??;
            let frame: Value = serde_json::from_str(text.to_text()?)?;
            if frame["command"]["request_id"] == "wait" {
                return Ok::<_, anyhow::Error>(frame["command"]["response"].clone());
            }
        }
    });
    let answer = if stopping {
        let shutdown = async {
            clock::sleep(Duration::from_millis(300)).await;
            host.stop().await
        };
        let (response, status) = tokio::join!(answer, shutdown);
        status?;
        response?
    } else {
        let value = answer.await?;
        host.stop().await?;
        value
    };
    assert_eq!(answer["value"]["call_id"], id, "{answer}");
    // Its Machine has not made the checkout, so nothing runs yet.
    assert_eq!(answer["value"]["state"], "queued", "{answer}");
    assert!(answer["value"]["waiting"]["reason"].is_string(), "{answer}");
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn release_socket_is_private_and_the_caller_holds_the_gate() -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = parent(root.path(), "tasks").await?;
    let path = host
        .ledger
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("rolling.sock");
    let info = path.metadata()?;
    assert_eq!(info.mode() & 0o777, 0o600);
    let mut client = tokio::net::UnixStream::connect(path).await?;
    if info.uid() != 0 {
        let _ = client.write_all(b"H").await;
        let result = tokio::io::BufReader::new(client).lines().next_line().await;
        assert!(!matches!(result, Ok(Some(_))));
    } else {
        client.write_all(b"H").await?;
        let mut lines = tokio::io::BufReader::new(client).lines();
        let line = lines.next_line().await?.context("missing report")?;
        let state: Value = serde_json::from_str(&line)?;
        assert_eq!(state["pid"], host.child.id().unwrap());
        assert!(state["blocked"].as_array().is_some());
        let reply = ask(&mut ws, &g, invoke("calls.start", task())).await?;
        assert_eq!(reply["error"]["admission"], "not_submitted", "{reply}");
        drop(lines);
        clock::sleep(Duration::from_millis(100)).await;
    }
    let list = ask(&mut ws, &g, invoke("calls.list", json!({}))).await?;
    assert_eq!(list["value"]["calls"], json!([]), "{list}");
    host.stop().await
}

async fn restart_reply(ws: &mut Socket) -> Result<Value> {
    let claim = "a read after a restart is answered by its 8 s deadline";
    within(Duration::from_secs(10), claim, async {
        loop {
            let text = ws.next().await.context("closed")??;
            let value: Value = serde_json::from_str(text.to_text()?)?;
            if value["command"]["command"] == "managed_call_reply" {
                return Ok::<_, anyhow::Error>(value["command"].clone());
            }
        }
    })
    .await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn restart_read_waits_for_the_new_grant() -> Result<()> {
    restart_poll(0).await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn restart_read_charges_authorization_to_the_original_wait() -> Result<()> {
    restart_poll(50000).await
}

async fn restart_poll(ms: u64) -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, old, cfg, key, enc, start, _) = setup(root.path(), "tasks").await?;
    let started = ask(&mut ws, &old, invoke("calls.start", task())).await?;
    let child = started["value"]["call"].as_str().context("missing call")?;
    drop(ws);
    host.stop().await?;
    let mut worker = snapshot(&start);
    worker["generation"] = start["session"]["generation"].clone();
    let host = Process::start(&cfg).await?;
    let mut ws = workers::inventory(&host, &key, &enc, worker).await?;
    let install = control(&mut ws).await?;
    let fresh = &install["request"]["action"]["grant"];
    assert_ne!(fresh["grant_id"], old["grant_id"]);
    let ack = |id: &Value| {
        Message::Text(json!({"type":"event","event":{"event":"execution_response","request_id":id,"response":{"kind":"call_gateway"}}}).to_string().into())
    };
    let frame = |id: &str, grant: &Value, action: Value| {
        Message::Text(json!({"type":"event","event":{"event":"managed_call","request_id":id,"grant":grant,"action":action}}).to_string().into())
    };
    let wait = invoke("calls.wait", json!({"call_id":child,"timeout_ms":ms}));
    ws.send(frame("stale", &old, wait.clone())).await?;
    assert_eq!(
        control(&mut ws).await?["response"]["error"]["code"],
        "gateway_unavailable"
    );
    ws.send(frame("retry", fresh, wait)).await?;
    ws.send(ack(&old["grant_id"])).await?;
    // A write is an ordering barrier. It must fail immediately, never run after ACK.
    let mut write = invoke("calls.start", task());
    write["operation"] = json!("second");
    ws.send(frame("write", fresh, write)).await?;
    let claim = "a write is refused at once, not after the 7 s that a read may wait";
    let refused = within(Duration::from_secs(6), claim, control(&mut ws)).await?;
    assert_eq!(refused["request_id"], "write", "{refused}");
    assert_eq!(refused["response"]["error"]["admission"], "not_submitted");
    if ms != 0 {
        // A full seven-second poll would now exceed the eight-second deadline.
        clock::sleep(Duration::from_secs(2)).await;
    }
    ws.send(ack(&install["request_id"])).await?;
    let read = restart_reply(&mut ws).await?;
    assert_eq!(read["request_id"], "retry");
    assert_eq!(read["response"]["value"]["call_id"], child, "{read}");
    let list = ask(&mut ws, fresh, invoke("calls.list", json!({}))).await?;
    assert_eq!(list["value"]["calls"].as_array().unwrap().len(), 1);
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn restart_read_cannot_outlive_or_override_the_grant() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, ws, _, cfg, key, enc, start, _) = setup(root.path(), "tasks").await?;
    drop(ws);
    host.stop().await?;
    let mut worker = snapshot(&start);
    worker["generation"] = start["session"]["generation"].clone();
    let host = Process::start(&cfg).await?;
    let mut ws = workers::inventory(&host, &key, &enc, worker).await?;
    let install = control(&mut ws).await?;
    let fresh = &install["request"]["action"]["grant"];
    let read = invoke("calls.list", json!({}));
    let send_read = |id: &str| {
        Message::Text(json!({"type":"event","event":{"event":"managed_call","request_id":id,"grant":fresh,"action":read}}).to_string().into())
    };
    let ack = |kind: &str| {
        Message::Text(json!({"type":"event","event":{"event":"execution_response","request_id":install["request_id"],"response":{"kind":kind}}}).to_string().into())
    };
    ws.send(send_read("expired")).await?;
    let before = clock::Instant::now();
    let reply = restart_reply(&mut ws).await?;
    assert!(before.elapsed() >= Duration::from_secs(7));
    assert_eq!(reply["request_id"], "expired");
    assert_eq!(reply["response"]["error"]["code"], "gateway_unavailable");
    ws.send(send_read("denied")).await?;
    ws.send(ack("closed")).await?;
    ws.send(ack("call_gateway")).await?;
    let denied = control(&mut ws).await?;
    assert_eq!(denied["request_id"], "denied");
    assert_eq!(denied["response"]["error"]["admission"], "not_submitted");
    assert_eq!(
        ask(&mut ws, fresh, read).await?["error"]["code"],
        "gateway_unavailable"
    );
    host.stop().await
}
