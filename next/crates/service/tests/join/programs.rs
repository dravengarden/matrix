// Read programs through the gateway. In the scripted cases this test plays the
// sandbox of the Machine; in the last one it relays to the real one.
use super::gateway::{control, grant};
use super::*;

async fn setup(root: &Path) -> Result<(Process, Socket, Value)> {
    let cfg = config(root)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["agent_calls"] = json!({"mode":"tasks"});
    v["agent_programs"] = json!(["fixture"]);
    v["agent_widgets"] = json!(true);
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let g = grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    workers::ready(&mut ws, &start, "w").await?;
    Ok((host, ws, g))
}

async fn send(ws: &mut Socket, frame: Value) -> Result<()> {
    Ok(ws.send(Message::Text(frame.to_string().into())).await?)
}

async fn read(ws: &mut Socket, g: &Value, id: &str, action: Value) -> Result<()> {
    let mut action = action;
    action["kind"] = json!("agent_read");
    send(ws, json!({"type":"event","event":{"event":"managed_call","request_id":id,"grant":g,"action":action}})).await
}

enum Seen {
    Step(Value, Value),
    Reply(Value),
}

async fn seen(ws: &mut Socket) -> Result<Seen> {
    loop {
        let text = awaited(ws.next()).await.context("closed")??;
        let v: Value = serde_json::from_str(text.to_text()?)?;
        let c = &v["command"];
        if c["command"] == "adapter_request" && c["payload"]["type"] == "program" {
            ensure!(c["adapter"] == "code" && c["payload"]["session"] == "n-a");
            return Ok(Seen::Step(
                c["request_id"].clone(),
                c["payload"]["step"].clone(),
            ));
        }
        if c["command"] == "managed_call_reply" {
            return Ok(Seen::Reply(c["response"].clone()));
        }
    }
}

async fn step(ws: &mut Socket, kind: &str) -> Result<(Value, Value)> {
    match seen(ws).await? {
        Seen::Step(id, step) if step["kind"] == kind => Ok((id, step)),
        Seen::Step(_, step) => anyhow::bail!("expected {kind}: {step}"),
        Seen::Reply(reply) => anyhow::bail!("expected {kind}: {reply}"),
    }
}

async fn said(ws: &mut Socket, id: Value, payload: Value) -> Result<()> {
    send(ws, json!({"type":"event","event":{"event":"adapter_response","request_id":id,"accepted":true,"payload":payload}})).await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn a_scripted_program_gets_reads_and_never_an_effect() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = setup(root.path()).await?;
    let code = "return await matrix.api.help(\"actions\")";
    read(
        &mut ws,
        &g,
        "r",
        json!({"code":code,"format":"body","timeout_ms":5000}),
    )
    .await?;
    let (id, start) = step(&mut ws, "start").await?;
    assert_eq!(start["typescript"], true);
    assert!(start["source"].as_str().unwrap().contains(code));
    assert!(start["sdk"].as_str().unwrap().contains("createSdk"));
    assert!(start["timeout_ms"].as_u64().unwrap() <= 5000);
    said(&mut ws, id, json!({"run":"one"})).await?;
    let (poll, _) = step(&mut ws, "poll").await?;
    let asked = [
        ("api.help", json!({"topic":"index"})),
        (
            "calls.start",
            json!({"provider":"codex","title":"t","purpose":"task","text":"x"}),
        ),
        ("widgets.list", json!({})),
        ("query.batch", json!({"queries":[]})),
        (
            "configuration.read",
            json!({"scope":"session","path":"/session_id"}),
        ),
        ("machines.list", json!({})),
        (
            "configuration.read",
            json!({"scope":"session","session_id":"n-foreign"}),
        ),
        ("accounts.list", json!({})),
        (
            "configuration.schema",
            json!({"scope":"service","path":"/fields"}),
        ),
        ("commands.list", json!({})),
        ("commands.read", json!({"command_id":"cmd-1"})),
    ];
    let calls: Vec<_> = (asked.iter().enumerate())
        .map(|(i, (op, args))| json!({"call":i,"operation":op,"arguments":args}))
        .collect();
    said(&mut ws, poll, json!({"calls":calls})).await?;
    let mut answers = vec![Value::Null; asked.len()];
    let mut poll = None;
    while poll.is_none() || answers.iter().any(Value::is_null) {
        let Seen::Step(id, step) = seen(&mut ws).await? else {
            anyhow::bail!("early reply")
        };
        if step["kind"] == "poll" {
            poll = Some(id);
            continue;
        }
        assert_eq!(
            (&step["kind"], &step["run"]),
            (&json!("reply"), &json!("one"))
        );
        answers[step["call"].as_u64().unwrap() as usize] = step["reply"].clone();
        said(&mut ws, id, json!({})).await?;
    }
    let read_list = answers[0]["ok"]["read"].as_array().unwrap();
    assert!(read_list.contains(&json!("api.help")) && answers[0]["ok"].get("note").is_none());
    assert_eq!(answers[1]["error"]["code"], "unknown_operation");
    assert_eq!(answers[2]["ok"]["widgets"], json!([]));
    assert_eq!(answers[3]["error"]["code"], "invalid_query");
    assert!(read_list.contains(&json!("configuration.read")));
    assert_eq!(answers[4]["ok"]["page"]["data"], "n-a", "{answers:?}");
    assert_eq!(answers[5]["ok"]["machines"][0]["connected"], true);
    assert_eq!(answers[6]["error"]["code"], "not_found");
    assert!(answers[7]["ok"].is_object(), "{answers:?}");
    assert!(read_list.contains(&json!("configuration.schema")));
    assert!(
        answers[8]["ok"]["page"]["data"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|f| f["key"] == "sessions.hibernate_after"))
    );
    for ((name, _), reply) in asked
        .iter()
        .zip(&answers)
        .filter(|((name, _), _)| name.starts_with("commands."))
    {
        assert!(!read_list.contains(&json!(name)));
        assert_eq!(reply["error"]["code"], "capability_disabled", "{reply}");
    }
    let done = json!({"frame":{"done":true,"value":{"x":1},"logs":"hello\n"}});
    said(&mut ws, poll.unwrap(), json!({"calls":[],"done":done})).await?;
    let Seen::Reply(r) = seen(&mut ws).await? else {
        anyhow::bail!("expected the answer")
    };
    assert_eq!(
        r,
        json!({"schema":1,"state":"ok","value":{"x":1},"logs":"hello\n"})
    );
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn scripted_limits_and_a_lost_sandbox() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = setup(root.path()).await?;
    // A Machine whose package is too old for programs refuses the first step.
    read(&mut ws, &g, "old", json!({"code":"return 1"})).await?;
    let (id, _) = step(&mut ws, "start").await?;
    send(&mut ws, json!({"type":"event","event":{"event":"adapter_response","request_id":id,"accepted":false,"detail":"not a file search"}})).await?;
    let Seen::Reply(r) = seen(&mut ws).await? else {
        anyhow::bail!("expected a refusal")
    };
    assert_eq!(r["error"]["code"], "runtime_unavailable", "{r}");
    // Two programs of one session run, a third waits and is then refused.
    for id in ["a", "b"] {
        read(&mut ws, &g, id, json!({"code":"return 1"})).await?;
        let (step, _) = step(&mut ws, "start").await?;
        said(&mut ws, step, json!({"run":id})).await?;
        self::step(&mut ws, "poll").await?;
    }
    read(
        &mut ws,
        &g,
        "c",
        json!({"code":"return 1","timeout_ms":200}),
    )
    .await?;
    let Seen::Reply(r) = seen(&mut ws).await? else {
        anyhow::bail!("expected a refusal")
    };
    assert_eq!(r["error"]["code"], "capacity");
    assert_eq!(r["error"]["scope"], "session");
    // They do not take the two places of the other calls.
    send(&mut ws, json!({"type":"event","event":{"event":"managed_call","request_id":"s","grant":g,"action":{"kind":"agent_status"}}})).await?;
    let status = control(&mut ws).await?;
    assert_eq!(status["response"]["state"], "ok", "{status}");
    host.stop().await
}

/// The resident's part: one line to the program and one line back.
async fn relay(socket: PathBuf, payload: Value) -> Value {
    tokio::task::spawn_blocking(move || {
        use std::io::{BufRead as _, BufReader, Write as _};
        let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
        writeln!(stream, "{payload}").unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    })
    .await
    .unwrap()
}

#[tasks::test]
#[ignore = "staged Pack, sandbox tools and MATRIX_NEXT_FILES"]
async fn sandboxed_program_of_an_agent() -> Result<()> {
    let files = std::env::var_os("MATRIX_NEXT_FILES").context("name the file program")?;
    let root = tempfile::tempdir()?;
    let socket = root.path().join("files.sock");
    let mut child = std::process::Command::new(files)
        .arg("--socket")
        .arg(&socket)
        .arg("--workspace")
        .arg(root.path())
        .spawn()?;
    let (host, mut ws, g) = setup(root.path()).await?;
    let mut ask = async |action: Value| -> Result<Value> {
        read(&mut ws, &g, "r", action).await?;
        let mut open = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                next = seen(&mut ws) => match next? {
                    Seen::Reply(reply) => return Ok(reply),
                    Seen::Step(id, step) => {
                        let payload = json!({"type":"program","session":"n-a","step":step});
                        let socket = socket.clone();
                        open.spawn(async move { (id, relay(socket, payload).await) });
                    }
                },
                Some(done) = open.join_next() => {
                    let (id, answer) = done?;
                    let (ok, value) = (answer["ok"] == true, answer["value"].clone());
                    send(&mut ws, json!({"type":"event","event":{"event":"adapter_response","request_id":id,"accepted":ok,"payload":value,"detail":answer["error"]}})).await?;
                }
            }
        }
    };
    let r = ask(json!({"code":r#"
        const [index, again] = await Promise.all([matrix.api.help("index"), cowboy.api.help({topic:"index"})]);
        const missing = (await matrix.widgets.list()).widgets;
        let typo = ""; try { await (matrix as any).calls.status("x"); } catch (e: any) { typo = e.message; }
        // The broker is reachable below the SDK; the service must hold the line.
        let raw: unknown = "none";
        try {
          const { env } = await import("cloudflare:workers");
          const res = await (env as any).GATEWAY.fetch("http://gateway/call", { method: "POST",
            body: JSON.stringify({ op: "calls.start", args: { provider: "codex", title: "t", purpose: "task", text: "x" } }) });
          raw = (await res.json()).error.code;
        } catch {}
        console.log("seen");
        return { same: JSON.stringify(index) === JSON.stringify(again), reads: index.read, missing, typo, raw };
    "#}))
    .await?;
    let value = &r["value"];
    assert_eq!(r["logs"], "seen\n", "{r}");
    assert_eq!(value["same"], true, "{r}");
    assert_eq!(value["missing"], json!([]));
    assert!(
        value["typo"]
            .as_str()
            .unwrap()
            .contains("matrix.calls.inspect(call_id)")
    );
    assert!(
        ["none", "unknown_operation"].contains(&value["raw"].as_str().unwrap()),
        "{r}"
    );
    eprintln!("below the SDK: {}", value["raw"]);

    // Its own session through the SDK, and no other one by any argument.
    let r = ask(json!({"code":r#"
        const me = matrix.session, info = await me.info(), refused: string[] = [];
        const pages = await Promise.all([me.usage(), me.events(), me.history(), me.search({query:"x"}), me.queue(), me.drafts()]);
        for (const read of [() => me.events({session_id:"n-b"} as any), () => me.message("none"), () => me.event(999999)])
          try { await read(); } catch (e: any) { refused.push(`${e.code} ${e.message}`); }
        return { id: info.id, usage: (pages[0] as any).session_id, items: Array.isArray((pages[1] as any).items), refused };
    "#}))
    .await?;
    let value = &r["value"];
    assert_eq!(
        (&value["id"], &value["usage"]),
        (&json!("n-a"), &json!("n-a")),
        "{r}"
    );
    assert_eq!(value["items"], true, "{r}");
    for (i, start) in [
        "invalid_argument session.events: invalid_argument: session_id is not accepted",
        "not_found session.message: not_found: message reads queued/draft messages",
        "not_found session.event: not_found: event seq not found in this session",
    ]
    .iter()
    .enumerate()
    {
        assert!(
            value["refused"][i].as_str().unwrap().starts_with(start),
            "{r}"
        );
    }

    // The cards: one batch per step, and only what this caller may read.
    let r = ask(json!({"code":r#"
        const m = matrix as any, refused: string[] = [];
        const [card, list, types] = await Promise.all([m.query({ref:"session:n-a"}), m.query({from:"session"}), m.describe("session")]);
        for (const read of [() => m.query({ref:"session:n-b"}), () => m.query({from:"route"}), () => m.query({from:"session",take:0})])
          try { const v = await read(); refused.push(v?.error ?? "answered"); } catch (e: any) { refused.push(e.code); }
        return { ref: card.ref, cards: typeof m.cards, total: list.total, types, refused };
    "#}))
    .await?;
    let value = &r["value"];
    assert_eq!(value["ref"], "session:n-a", "{r}");
    assert_eq!(value["cards"], "object", "{r}");
    assert!(value["total"].as_u64() >= Some(1), "{r}");
    assert!(
        value["types"].as_str().unwrap().contains("SessionCard"),
        "{r}"
    );
    assert_eq!(
        value["refused"],
        json!(["not_found", "not_found", "invalid_query"]),
        "{r}"
    );

    // The line would not take these. It stays, as the next programs show.
    let deep = "let v = 0; for (let i = 0; i < 80; i++) v = [v];";
    let r = ask(json!({"code":format!("{deep} return v;")})).await?;
    assert_eq!(r["error"]["code"], "result_not_json", "{r}");
    let call = format!(
        "{deep} try {{ await matrix.calls.list(v as any); }} catch (e: any) {{ return e.code; }}"
    );
    let r = ask(json!({"code":call})).await?;
    assert_eq!(r["value"], "invalid_argument", "{r}");

    let r = ask(json!({"code":"return (","language":"js"})).await?;
    assert_eq!(r["error"]["code"], "compile_error", "{r}");
    let r = ask(json!({"code":"while (true) {}","timeout_ms":1500})).await?;
    assert_eq!(r["error"]["code"], "timeout", "{r}");
    let module = "export default async function({matrix}) { return 'x'.repeat(20000) }";
    let r = ask(json!({"code":module,"format":"module","language":"js"})).await?;
    assert_eq!(r["error"]["code"], "result_too_large", "{r}");

    // A larger structured result comes back through the resource of the shim.
    let r = ask(json!({"code":"return { rows: ['x'.repeat(20000)] }"})).await?;
    let uri = r["value"]["resource_uri"].as_str().unwrap();
    let code = format!("// cowboy:mcp-overflow-read {uri}");
    let r = ask(json!({"code":code,"language":"js"})).await?;
    let text = r["value"]["contents"][0]["text"].as_str().unwrap();
    let full: Value = serde_json::from_str(text)?;
    assert_eq!(
        full["structuredContent"]["rows"][0].as_str().unwrap().len(),
        20000
    );
    child.kill()?;
    child.wait()?;
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn deep_event_reply_is_a_small_error_and_the_program_continues() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = setup(root.path()).await?;
    let input = (0..57).fold(json!(42), |value, _| json!([value]));
    super::super::event(
        &mut ws,
        2,
        json!({"event":"update","update":{
            "sessionUpdate":"tool_call","toolCallId":"deep","title":"Read","rawInput":input
        }}),
    )
    .await?;
    super::live_controls::wait_for_position(&host, "n-a", 2).await?;
    read(
        &mut ws,
        &g,
        "deep",
        json!({"code":"return 1","timeout_ms":20000}),
    )
    .await?;
    let (id, _) = step(&mut ws, "start").await?;
    said(&mut ws, id, json!({"run":"one"})).await?;
    let (mut poll, _) = step(&mut ws, "poll").await?;
    for (call, describe) in [(1, false), (2, true)] {
        said(&mut ws,poll,json!({"calls":[{"call":call,"operation":"sessions.event",
            "arguments":{"session_id":"n-a","seq":1,"path":"/update/rawInput","describe":describe}}]})).await?;
        let mut next = None;
        let mut reply = None;
        while next.is_none() || reply.is_none() {
            let claim = "too large a reply is an answer, not a wait for the 20 s of the program";
            let Seen::Step(id, step) =
                within(Duration::from_secs(10), claim, seen(&mut ws)).await?
            else {
                anyhow::bail!("program ended before its reply")
            };
            if step["kind"] == "poll" {
                next = Some(id);
            } else {
                assert_eq!(step["kind"], "reply");
                assert_eq!(step["run"], "one");
                assert_eq!(step["call"], call);
                reply = Some(step["reply"].clone());
                said(&mut ws, id, json!({})).await?;
            }
        }
        let reply = reply.unwrap();
        if describe {
            assert!(reply["ok"].is_object(), "{reply}");
        } else {
            assert_eq!(reply["error"]["code"], "reply_too_large", "{reply}");
        }
        poll = next.unwrap();
    }
    said(
        &mut ws,
        poll,
        json!({"done":{"frame":{"done":true,"value":1}}}),
    )
    .await?;
    let Seen::Reply(r) = seen(&mut ws).await? else {
        anyhow::bail!("not done")
    };
    assert_eq!(r["value"], 1, "{r}");
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn program_cancel_releases_only_the_matching_run_even_during_start() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, g) = setup(root.path()).await?;
    let cancel = |id: &str| json!({"type":"event","event":{"event":"managed_call","request_id":format!("cancel-program-{id}"),"grant":g,"action":{"kind":"agent_invoke","action":"programs.cancel","arguments":null}}});
    for id in ["a", "b"] {
        read(&mut ws, &g, id, json!({"code":"while(true){}"})).await?;
        let (start, _) = step(&mut ws, "start").await?;
        said(&mut ws, start, json!({"run":id})).await?;
        step(&mut ws, "poll").await?;
    }
    let mut stale = cancel("b");
    stale["event"]["grant"]["grant_id"] = json!("different");
    send(&mut ws, stale).await?;
    let mut ordinary = cancel("b");
    ordinary["event"]["request_id"] = json!("call-ordinary-1");
    send(&mut ws, ordinary).await?;
    let Seen::Reply(refusal) = seen(&mut ws).await? else {
        anyhow::bail!("ordinary call cancelled a program")
    };
    assert_eq!(refusal["error"]["code"], "unknown_operation");
    send(&mut ws, cancel("a")).await?;
    let (id, c) = within(
        Duration::from_secs(10),
        "a cancel ends its run at once, not at the 14 s of a program",
        step(&mut ws, "cancel"),
    )
    .await?;
    assert_eq!(c["run"], "a");
    said(&mut ws, id, json!({})).await?;
    send(&mut ws, cancel("a")).await?;
    read(&mut ws, &g, "c", json!({"code":"return 1"})).await?;
    let (start, _) = step(&mut ws, "start").await?;
    send(&mut ws, cancel("c")).await?;
    said(&mut ws, start, json!({"run":"late"})).await?;
    let (id, c) = within(
        Duration::from_secs(10),
        "a cancel ends its run at once, not at the 14 s of a program",
        step(&mut ws, "cancel"),
    )
    .await?;
    assert_eq!(c["run"], "late");
    said(&mut ws, id, json!({})).await?;
    send(&mut ws, cancel("b")).await?;
    let (_, c) = step(&mut ws, "cancel").await?;
    assert_eq!(c["run"], "b");
    host.stop().await
}
