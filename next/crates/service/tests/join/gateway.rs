// Real host and Journal, synthetic Machine and account.
use super::*;

async fn control(ws: &mut Socket) -> Result<Value> {
    loop {
        let text = timeout(Duration::from_secs(4), ws.next())
            .await?
            .context("closed")??;
        let v: Value = serde_json::from_str(text.to_text()?)?;
        ensure!(
            v["frame"]["type"] != "core_command",
            "unexpected worker command"
        );
        if v["command"]["command"] == "adapter_request" {
            continue;
        }
        if v["type"] == "command" {
            return Ok(v["command"].clone());
        }
    }
}
async fn ask(ws: &mut Socket, g: &Value, action: Value) -> Result<Value> {
    let frame = json!({"type":"event","event":{"event":"managed_call","request_id":"ask","grant":g,"action":action}});
    ws.send(Message::Text(frame.to_string().into())).await?;
    let cmd = control(ws).await?;
    ensure!(
        cmd["command"] == "managed_call_reply" && cmd["request_id"] == "ask",
        "missing correlated reply"
    );
    Ok(cmd["response"].clone())
}
fn invoke(name: &str, args: Value) -> Value {
    json!({"kind":"agent_invoke","action":name,"arguments":args,"operation":"op"})
}
fn task() -> Value {
    json!({"provider":"codex","title":"test","purpose":"task","text":"work"})
}
async fn parent(root: &Path, mode: &str) -> Result<(Process, Socket, Value)> {
    let cfg = config(root)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["agent_calls"] = json!({"mode":mode});
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let install = control(&mut ws).await?;
    assert_eq!(install["request"]["service_id"], SERVICE_ID);
    assert_eq!(install["request"]["machine_id"], "fixture");
    let g = install["request"]["action"]["grant"].clone();
    assert_eq!(g["parent_session_id"], "n-a");
    let ack = json!({"type":"event","event":{"event":"execution_response","request_id":install["request_id"],"response":{"kind":"call_gateway"}}});
    ws.send(Message::Text(ack.to_string().into())).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    workers::ready(&mut ws, &start, "w").await?;
    Ok((host, ws, g))
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn agent_list_does_not_admit_tasks() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = parent(root.path(), "list").await?;
    let answer = ask(&mut ws, &g, invoke("calls.start", task())).await?;
    assert_eq!(answer["state"], "error");
    let list = ask(&mut ws, &g, invoke("calls.list", json!({}))).await?;
    assert_eq!(list["value"]["calls"], json!([]), "{list}");
    host.stop().await
}
#[tokio::test]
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
    assert_eq!(
        ask(&mut ws, &g, json!({"kind":"agent_status"})).await?["state"],
        "ok"
    );
    let help=ask(&mut ws,&g,json!({"kind":"agent_read","language":"js","code":"return await cowboy.api.help(\"calls\");"})).await?;
    assert!(help["value"].as_str().unwrap().contains("calls.start"));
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

#[tokio::test]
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
