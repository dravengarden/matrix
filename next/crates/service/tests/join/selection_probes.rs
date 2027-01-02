use super::*;

struct Rv {
    host: Process,
    cfg: PathBuf,
    ws: Socket,
    grants: std::collections::BTreeMap<String, Value>,
    root: tempfile::TempDir,
}
impl Rv {
    async fn command(&mut self, name: &str) -> Result<Value> {
        loop {
            let f = read(&mut self.ws)
                .await
                .with_context(|| format!("waiting for {name}"))?;
            if f["type"] == "command" {
                let c = f["command"].clone();
                let g = &c["request"]["action"]["grant"];
                if g.is_object() {
                    self.grants
                        .insert(g["parent_session_id"].as_str().unwrap().into(), g.clone());
                    let ack = json!({"type":"event","event":{"event":"execution_response","request_id":c["request_id"],"response":{"kind":"call_gateway"}}});
                    self.ws.send(Message::Text(ack.to_string().into())).await?;
                    if name == "grant" {
                        return Ok(g.clone());
                    }
                    continue;
                }
                if c["command"] == name {
                    return Ok(c);
                }
                ensure!(false, "wanted {name}: {c}");
            }
            if f["frame"]["type"] == "core_command" {
                let c = f["frame"]["command"].clone();
                if c["command"] == name {
                    return Ok(c);
                }
                ensure!(false, "wanted {name}: {c}");
            }
        }
    }
    async fn ev(&mut self, s: &str, w: &str, n: u64, b: Value) -> Result<()> {
        send(&mut self.ws, json!({"type":"worker_event","session_id":s,"worker_epoch":w,"runtime_seq":n,"event":b})).await
    }
    async fn launch(&mut self, s: &str, w: &str, m: &str) -> Result<Value> {
        let id = self.command("adapter_request").await?["request_id"].clone();
        reply(&mut self.ws, id, &format!("/worktrees/{s}"), true).await?;
        let start = self.command("ensure_session").await?;
        ensure!(start["session"]["session_id"] == s, "{start}");
        let mut snap = snapshot(&start);
        snap["worker_epoch"] = json!(w);
        send(&mut self.ws, json!({"type":"snapshot","worker":snap})).await?;
        self.ev(s, w, 1, mode(m)).await?;
        self.ev(s, w, 2, json!({"event":"agent_session_id","agent_session_id":format!("t-{s}"),"materialized":true})).await?;
        self.ev(s, w, 3, json!({"event":"status","state":"running"}))
            .await?;
        Ok(start)
    }
    async fn ask(&mut self, s: &str, op: &str, args: Value) -> Result<()> {
        let g = self.grants[s].clone();
        let f = json!({"type":"event","event":{"event":"managed_call","request_id":op,"grant":g,"action":{"kind":"agent_invoke","action":"review.start","arguments":args,"operation":op}}});
        self.ws.send(Message::Text(f.to_string().into())).await?;
        Ok(())
    }
    async fn answered(&mut self) -> Result<Value> {
        Ok(self.command("managed_call_reply").await?["response"].clone())
    }
}
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn rv_prompt(task: &str, path: &str) -> String {
    format!(
        "Review this code for concrete defects with one Matrix managed review. Call review.start exactly once with:\n- task: \"{task}\"\n- base: the full SHA\n- root: \"/worktrees/n-a\"\n- files: [\"{path}\"]\n- focus: the question"
    )
}
async fn rv_setup() -> Result<Rv> {
    let root = tempfile::tempdir()?;
    let cfg = setup(root.path())?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["worktree_view"] = json!(["fixture"]);
    v["selection_review"] = json!(["fixture"]);
    v["call_view"] = json!(true);
    v["reviews"] = json!(true);
    v["agent_calls"] = json!({"mode":"reviews"});
    v["account"]["policy"]["limits"]["turns_at_once"] = json!(4);
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let ws = online(&host, &key, &enc).await?;
    let mut r = Rv {
        host,
        cfg,
        ws,
        grants: Default::default(),
        root,
    };
    api(&r.host, &projects::create("n-a")).await?;
    r.launch("n-a", "w", "agent").await?;
    let p = r.command("prompt").await?;
    let id = p["command_id"].clone();
    for (n, b) in [
        (
            4,
            json!({"event":"turn_started","command_id":id,"turn_id":id}),
        ),
        (
            5,
            json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","messageId":"m","content":{"type":"text","text":"done"}}}),
        ),
        (
            6,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
    ] {
        r.ev("n-a", "w", n, b).await?;
    }
    until(&r.host, "n-a", |s| {
        s["last"] == 6 && s["activity"] == "idle"
    })
    .await?;
    api(&r.host, &fork("n-f", None)).await?;
    api(&r.host, &json!({"tag":"prompt","session":"n-f","operation":"ask","text":rv_prompt("task-1", "src/a.rs")})).await?;
    r.launch("n-f", "wf", "agent").await?;
    Ok(r)
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn rv_selection_gate() -> Result<()> {
    let mut r = rv_setup().await?;
    let good = json!({"task":"task-1","base":HEAD,"root":"/worktrees/n-a","files":["src/a.rs"],"focus":"look","notify":true});
    let p = r.command("prompt").await?;
    let id = p["command_id"].clone();
    println!("RV grants {:?}", r.grants.keys());
    // before the turn has started nothing is active
    r.ask("n-f", "early", good.clone()).await?;
    let a = r.answered().await?;
    println!("RV before start {a}");
    ensure!(
        a["state"] == "error" && a["error"]["admission"] == "not_submitted",
        "{a}"
    );
    r.ev(
        "n-f",
        "wf",
        4,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    until(&r.host, "n-f", |s| s["last"].as_u64().unwrap_or(0) >= 4).await?;
    for (what, change) in [
        ("preset", json!({"preset":"luna-6-low"})),
        ("other file", json!({"files":["src/b.rs"]})),
        ("two files", json!({"files":["src/a.rs","src/b.rs"]})),
        ("no file", json!({"files":[]})),
        ("other task", json!({"task":"task-2"})),
        ("other root", json!({"root":"/worktrees/n-f"})),
        ("escape", json!({"files":["../secret"]})),
        ("provider", json!({"provider":"claude"})),
        ("risk", json!({"risk":"high"})),
        ("session", json!({"session":"n-a"})),
    ] {
        let mut q = good.clone();
        for (k, v) in change.as_object().unwrap() {
            q[k] = v.clone();
        }
        r.ask("n-f", &format!("bad-{}", what.replace(' ', "-")), q)
            .await?;
        let a = r.answered().await?;
        ensure!(
            a["state"] == "error" && a["error"]["admission"] == "not_submitted",
            "{what} {a}"
        );
        println!("RV refused {what}");
    }
    // the source itself (not a fork) has no such right
    r.ask("n-a", "src", good.clone()).await?;
    ensure!(r.answered().await?["state"] == "error");
    // a wrong Machine answer
    for bad in [
        json!({"path":"src/b.rs","blob":HEAD,"base":HEAD,"commit":HEAD}),
        json!({"path":"src/a.rs","blob":HEAD,"base":"b".repeat(40),"commit":HEAD}),
    ] {
        r.ask("n-f", "machine", good.clone()).await?;
        let c = r.command("adapter_request").await?;
        ensure!(
            c["adapter"] == "code"
                && c["payload"]
                    == json!({"type":"selection","root":"/worktrees/n-a","source":"/source","path":"src/a.rs","base":HEAD}),
            "{c}"
        );
        super::super::files::answer(&mut r.ws, &c["request_id"], true, bad).await?;
        ensure!(r.answered().await?["state"] == "error");
    }
    // two orders at once for one prompt
    let shot = json!({"path":"src/a.rs","blob":"c".repeat(40),"base":HEAD,"commit":"d".repeat(40)});
    r.ask("n-f", "one", good.clone()).await?;
    let c1 = r.command("adapter_request").await?;
    r.ask("n-f", "two", good.clone()).await?;
    let c2 = r.command("adapter_request").await?;
    super::super::files::answer(&mut r.ws, &c1["request_id"], true, shot.clone()).await?;
    super::super::files::answer(&mut r.ws, &c2["request_id"], true, shot.clone()).await?;
    let mut both = vec![];
    let mut child_start = Value::Null;
    while both.len() < 2 {
        let f = read(&mut r.ws).await?;
        let c = f["command"].clone();
        if f["frame"]["command"]["command"] == "ensure_session" {
            child_start = f["frame"]["command"].clone();
        }
        if c["command"] == "managed_call_reply" {
            both.push((c["request_id"].clone(), c["response"].clone()));
        } else if c["command"] == "adapter_request" {
            println!("RV checkout for child {}", c["payload"]);
            let s = c["payload"]["session_id"].as_str().unwrap().to_owned();
            reply(
                &mut r.ws,
                c["request_id"].clone(),
                &format!("/worktrees/{s}"),
                true,
            )
            .await?;
        } else if c.is_object() {
            println!("RV other {c}");
        }
    }
    println!("RV two at once {both:?}");
    ensure!(both.iter().filter(|(_, a)| a["state"] == "ok").count() == 1);
    let (won, first) = both
        .iter()
        .find(|(_, a)| a["state"] == "ok")
        .unwrap()
        .clone();
    let won = won.as_str().unwrap().to_owned();
    // same operation, other content
    let mut other = good.clone();
    other["focus"] = json!("something else");
    r.ask("n-f", &won, other).await?;
    let mut a = Value::Null;
    while a.is_null() {
        let f = read(&mut r.ws).await?;
        if f["command"]["command"] == "managed_call_reply" {
            a = f["command"]["response"].clone();
        }
        if f["frame"]["command"]["command"] == "ensure_session" {
            child_start = f["frame"]["command"].clone();
        }
        if f["command"]["command"] == "adapter_request" {
            let s = f["command"]["payload"]["session_id"]
                .as_str()
                .unwrap()
                .to_owned();
            reply(
                &mut r.ws,
                f["command"]["request_id"].clone(),
                &format!("/worktrees/{s}"),
                true,
            )
            .await?;
        }
    }
    ensure!(
        a["state"] == "error" && a["error"]["admission"] == "unknown",
        "{a}"
    );
    r.ask("n-f", &won, good.clone()).await?;
    let mut same = Value::Null;
    while same.is_null() {
        let f = read(&mut r.ws).await?;
        if f["command"]["command"] == "managed_call_reply" {
            same = f["command"]["response"].clone();
        }
        if f["frame"]["command"]["command"] == "ensure_session" {
            child_start = f["frame"]["command"].clone();
        }
        if f["command"]["command"] == "adapter_request" {
            let s = f["command"]["payload"]["session_id"]
                .as_str()
                .unwrap()
                .to_owned();
            reply(
                &mut r.ws,
                f["command"]["request_id"].clone(),
                &format!("/worktrees/{s}"),
                true,
            )
            .await?;
        }
    }
    ensure!(same["value"]["call"] == first["value"]["call"], "{same}");
    let child = first["value"]["child"].as_str().unwrap().to_owned();
    while child_start.is_null() {
        let f = read(&mut r.ws).await?;
        if f["frame"]["command"]["command"] == "ensure_session" {
            child_start = f["frame"]["command"].clone();
        }
        if f["command"]["command"] == "adapter_request" {
            let s = f["command"]["payload"]["session_id"]
                .as_str()
                .unwrap()
                .to_owned();
            reply(
                &mut r.ws,
                f["command"]["request_id"].clone(),
                &format!("/worktrees/{s}"),
                true,
            )
            .await?;
        }
    }
    ensure!(child_start["session"]["session_id"] == child);
    // Launch preferences are applied by the worker, not part of snapshot identity.
    let preferences = child_start["session"]
        .as_object_mut()
        .unwrap()
        .remove("initial_config_preferences")
        .context("missing review preferences")?;
    assert_eq!(
        preferences,
        json!({"model":"gpt-6.3-astra","reasoning_effort":"medium"})
    );
    let mut snap = snapshot(&child_start);
    snap["worker_epoch"] = json!("wc");
    send(&mut r.ws, json!({"type":"snapshot","worker":snap})).await?;
    let review_options = |access| {
        let mut report = mode(access);
        for (id, value) in preferences.as_object().unwrap() {
            report["options"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":id,"currentValue":value}));
        }
        report
    };
    r.ev(&child, "wc", 1, review_options("agent")).await?;
    r.ev(&child, "wc", 2, json!({"event":"status","state":"running"}))
        .await?;
    let set = r.command("set_config_option").await?;
    println!("RV child mode {} {}", set["session_id"], set["value"]);
    ensure!(set["session_id"] == child && set["value"] == "read-only");
    r.ev(&child, "wc", 3, review_options("read-only")).await?;
    let p = r.command("prompt").await?;
    let text = p["content"][0]["text"].as_str().unwrap().to_owned();
    ensure!(
        text.contains(&"d".repeat(40))
            && text.contains(&"c".repeat(40))
            && text.contains("\"src/a.rs\""),
        "{text}"
    );
    println!("RV child prompt: {text}");
    // an agent must not see the path of the selection; the person does
    let token = admin(&r.cfg, "issue", "session", "n-f").await?;
    let reads = "calls,selection,review_model";
    let forecast = api_reading(&r.host, &json!({"tag":"history","session":"n-f"}), reads).await?;
    ensure!(
        forecast["summary"]["review_model"] == "astra-6-3-medium",
        "{forecast}"
    );
    let ag = format!(
        "Authorization: Bearer {token}\r\n{}: {reads}\r\n",
        service::http::READS
    );
    let (code, body) = r
        .host
        .request(
            service::PATH,
            Some(&json!({"tag":"history","session":child}).to_string()),
            &ag,
        )
        .await?;
    ensure!(
        code == 200
            && serde_json::from_str::<Value>(&body)?["summary"]["call"]["preset"].is_null()
            && serde_json::from_str::<Value>(&body)?["summary"]["call"]["selection"].is_null()
    );
    let legacy = api_reading(
        &r.host,
        &json!({"tag":"history","session":child}),
        "calls,selection",
    )
    .await?;
    ensure!(legacy["summary"]["call"]["preset"].is_null());
    let mine = api_reading(&r.host, &json!({"tag":"history","session":child}), reads).await?;
    ensure!(
        mine["summary"]["call"]["preset"] == "astra-6-3-medium"
            && mine["summary"]["call"]["selection"]["captured"]["path"] == "src/a.rs",
        "{}",
        mine["summary"]["call"]
    );
    // the child itself cannot order a review
    let kid = format!(
        "Authorization: Bearer {}\r\n",
        admin(&r.cfg, "issue", "session", &child).await?
    );
    ensure!(
        r.host
            .request(
                "/v1/repository/file-blob",
                Some(&json!({"session":"n-a","path":"a"}).to_string()),
                &kid
            )
            .await?
            .0
            == 403
    );
    println!("RV rollback {}", older(r.root.path())?);
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn rv_selection_turn_ends_or_killed_during_capture() -> Result<()> {
    for case in ["ends", "kill"] {
        let mut r = rv_setup().await?;
        let good = json!({"task":"task-1","files":["src/a.rs"],"notify":true});
        let id = r.command("prompt").await?["command_id"].clone();
        r.ev(
            "n-f",
            "wf",
            4,
            json!({"event":"turn_started","command_id":id,"turn_id":id}),
        )
        .await?;
        until(&r.host, "n-f", |s| s["last"].as_u64().unwrap_or(0) >= 4).await?;
        r.ask("n-f", "one", good.clone()).await?;
        let c = r.command("adapter_request").await?;
        let shot =
            json!({"path":"src/a.rs","blob":"c".repeat(40),"base":HEAD,"commit":"d".repeat(40)});
        if case == "ends" {
            r.ev(
                "n-f",
                "wf",
                5,
                json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
            )
            .await?;
            until(&r.host, "n-f", |s| s["activity"] == "idle").await?;
            super::super::files::answer(&mut r.ws, &c["request_id"], true, shot).await?;
            let a = r.answered().await?;
            println!("RV ended during capture {a}");
            ensure!(a["state"] == "error");
        } else {
            r.host.child.kill().await?;
            r.host = Process::start(&r.cfg).await?;
        }
        let l = api(&r.host, &json!({"tag":"list"})).await?;
        ensure!(l["sessions"].as_array().unwrap().len() == 2, "{l}");
        r.host.stop().await?;
    }
    Ok(())
}
