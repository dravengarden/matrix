use super::*;

async fn rv_ready(
    root: &Path,
    m: &str,
) -> Result<(Process, PathBuf, PathBuf, String, Socket, Value, u64)> {
    rv_ready_with(root, m, setup(root)?).await
}
async fn rv_ready_with(
    root: &Path,
    m: &str,
    cfg: PathBuf,
) -> Result<(Process, PathBuf, PathBuf, String, Socket, Value, u64)> {
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let mut c = projects::create("n-a");
    c["mode"] = json!(m);
    api_reading(&host, &c, "").await?;
    let id = loop {
        let f = read(&mut ws).await?;
        if f["command"]["command"] == "adapter_request" {
            break f["command"]["request_id"].clone();
        }
    };
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    send(
        &mut ws,
        json!({"type":"snapshot","worker":snapshot(&start)}),
    )
    .await?;
    event(&mut ws, 1, mode(m)).await?;
    event(
        &mut ws,
        2,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
    )
    .await?;
    event(&mut ws, 3, json!({"event":"status","state":"running"})).await?;
    let prompt = workers::next(&mut ws, "prompt").await?;
    let mut seq = 3;
    answer(&mut ws, &mut seq, &prompt["command_id"], "ANSWER").await?;
    ends(&mut ws, &mut seq, &prompt["command_id"]).await?;
    until(&host, "n-a", |s| {
        s["last"] == seq && s["activity"] == "idle"
    })
    .await?;
    Ok((host, cfg, key, enc, ws, start, seq))
}
fn rv_stage(rev: u64, sources: Value, account: &str) -> Value {
    json!({"action":"stage","session":"n-a","revision":rev,"sources":sources,"target":{"provider":"codex","account":account,"linked":true,"project":"demo"},"machine":"fixture"})
}
fn rv_send(op: &str, text: &str, rev: u64) -> Value {
    json!({"action":"send","session":"n-a","revision":rev,"operation":op,"text":text})
}
async fn rv_others(host: &Process) -> Result<Vec<String>> {
    let l = api(host, &json!({"tag":"list"})).await?;
    let rows = l["sessions"].as_array().context(l.to_string())?;
    Ok(rows
        .iter()
        .map(|s| s["session"].as_str().unwrap().to_owned())
        .filter(|s| s != "n-a")
        .collect())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn rv_handoff_race_and_kill() -> Result<()> {
    for delay in [0u64, 1, 3, 6, 10, 20, 40, 80] {
        let root = tempfile::tempdir()?;
        let (mut host, cfg, key, enc, _ws, start, seq) = rv_ready(root.path(), "read-only").await?;
        let (c, b) = handoff_call(&host, rv_stage(0, json!(["n-a"]), "fixture")).await?;
        ensure!(c == 200, "stage {c} {b}");
        let (x, y) = (rv_send("dev-a", "alpha", 1), rv_send("dev-b", "beta", 1));
        let (rx, ry, _) = tokio::join!(
            handoff_call(&host, x.clone()),
            handoff_call(&host, y.clone()),
            async {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                // SIGKILL in the middle
                let pid = host.child.id().unwrap();
                std::process::Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .status()
                    .unwrap();
            }
        );
        let first: Vec<_> = [&rx, &ry]
            .iter()
            .map(|r| r.as_ref().map(|v| v.0).unwrap_or(0))
            .collect();
        host.child.kill().await.ok();
        host = Process::start(&cfg).await?;
        let mut codes = vec![];
        for _ in 0..2 {
            for q in [&x, &y] {
                codes.push(handoff_call(&host, q.clone()).await?.0);
            }
        }
        let made = rv_others(&host).await?;
        println!("RV race delay {delay} first {first:?} retry {codes:?} made {made:?}");
        ensure!(made.len() == 1, "destinations {made:?}");
        ensure!(codes.iter().filter(|c| **c == 200).count() == 2);
        let page = api(&host, &json!({"tag":"history","session":made[0]})).await?;
        ensure!(page["items"].as_array().unwrap().len() == 1, "{page}");
        let kept = page["items"][0]["text"].as_str().unwrap().to_owned();
        ensure!(
            page["summary"]["mode"] == "read-only",
            "mode {}",
            page["summary"]["mode"]
        );
        // delivery exactly once
        let mut w = snapshot(&start);
        w["generation"] = start["session"]["generation"].clone();
        w["last_runtime_seq"] = json!(seq);
        w["agent_session_id"] = json!("thread");
        let mut ws = line(&host, &key, &enc, vec![w]).await?;
        let id = loop {
            let f = read(&mut ws).await?;
            if f["command"]["command"] == "adapter_request" {
                break f["command"]["request_id"].clone();
            }
            ensure!(f["frame"]["type"] != "core_command", "{f}");
        };
        reply(&mut ws, id, &format!("/worktrees/{}", made[0]), true).await?;
        let s = workers::next(&mut ws, "ensure_session").await?;
        ensure!(s["session"]["session_id"] == made[0]);
        let mut snap = snapshot(&s);
        snap["worker_epoch"] = json!("w2");
        send(&mut ws, json!({"type":"snapshot","worker":snap})).await?;
        let ev = |n: u64, b: Value| json!({"type":"worker_event","session_id":made[0],"worker_epoch":"w2","runtime_seq":n,"event":b});
        send(&mut ws, ev(1, mode("agent"))).await?;
        send(&mut ws, ev(2, json!({"event":"status","state":"running"}))).await?;
        let set = workers::next(&mut ws, "set_config_option").await?;
        ensure!(set["value"] == "read-only", "{set}");
        send(&mut ws, ev(3, mode("read-only"))).await?;
        let p = workers::next(&mut ws, "prompt").await?;
        let t = p["content"][0]["text"].as_str().unwrap();
        ensure!(
            t.contains("ANSWER") && t.ends_with(&kept) && p["session_id"] == made[0],
            "{t}"
        );
        quiet(&mut ws).await?;
        host.stop().await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn rv_handoff_rights() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut host, cfg, _key, _enc, _ws, _start, _seq) = rv_ready(root.path(), "read-only").await?;
    let token = admin(&cfg, "issue", "session", "n-a").await?;
    for q in [
        json!({"action":"read","session":"n-a"}),
        rv_stage(0, json!(["n-a"]), "fixture"),
    ] {
        let r = host
            .request(
                "/v1/handoff",
                Some(&q.to_string()),
                &format!("Authorization: Bearer {token}\r\n"),
            )
            .await?;
        println!("RV agent {r:?}");
        ensure!(r.0 == 403);
    }
    let agent_fork = |linked: bool| {
        let mut q = fork("n-ag", None);
        if linked {
            q["target"] =
                json!({"linked":true,"provider":"codex","account":"fixture","project":"demo"});
        }
        q
    };
    for l in [false, true] {
        let r = host
            .request(
                service::PATH,
                Some(&agent_fork(l).to_string()),
                &format!("Authorization: Bearer {token}\r\n"),
            )
            .await?;
        println!("RV agent fork linked={l} {r:?}");
        ensure!(r.0 != 200);
    }
    // sessions of somebody else and of an agent
    api(&host, &json!({"tag":"create","provider":"codex","session":"n-x","operation":"x","project":"demo"})).await?;
    api(&host, &json!({"tag":"create","provider":"codex","session":"n-y","operation":"y","project":"demo"})).await?;
    host.child.kill().await?;
    {
        let db = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
        db.write_with(|tx| {
            for (s, o) in [("n-x", "\"person\":\"other\""), ("n-y", "\"agent\":\"n-z\"")] {
                let raw: Vec<u8> = tx.query_row("SELECT registration FROM service_sessions WHERE session=?", [s], |r| r.get(0))?;
                let text = String::from_utf8(raw)?;
                println!("RV reg {text}");
                let mut v: Value = serde_json::from_str(&text)?;
                let person = v["owner"].clone();
                let key = person.as_object().map(|o| o.keys().next().unwrap().clone());
                v["owner"] = match (&key, s) {
                    (Some(k), "n-x") => json!({k.clone():"other"}),
                    (Some(k), _) => json!({if k == "Person" {"Agent".to_owned()} else {"agent".to_owned()}:"n-z"}),
                    _ => anyhow::bail!("owner {person} {o}"),
                };
                tx.execute("UPDATE service_sessions SET registration=? WHERE session=?", (serde_json::to_vec(&v)?, s))?;
            }
            Ok(())
        })?;
    }
    host = Process::start(&cfg).await?;
    for s in ["n-x", "n-y", "n-none"] {
        let r = handoff_call(&host, rv_stage(0, json!(["n-a", s]), "fixture")).await?;
        println!("RV source {s} {r:?}");
        ensure!(r.0 == 409);
        let mut q = rv_stage(0, json!([]), "fixture");
        q["session"] = json!(s);
        ensure!(handoff_call(&host, q).await?.0 == 409);
        ensure!(
            handoff_call(&host, json!({"action":"read","session":s}))
                .await?
                .0
                == 409
        );
        let mut f = fork("n-steal", None);
        f["source"] = json!(s);
        f["target"] =
            json!({"linked":true,"provider":"codex","account":"fixture","project":"demo"});
        ensure!(api(&host, &f).await.is_err());
        f["target"] = json!({"model":"large"});
        ensure!(api(&host, &f).await.is_err());
    }
    // wrong account, provider, project
    for (k, v) in [
        ("account", "none"),
        ("provider", "claude-code"),
        ("project", "none"),
    ] {
        let mut q = rv_stage(0, json!(["n-a"]), "fixture");
        q["target"][k] = json!(v);
        ensure!(handoff_call(&host, q).await?.0 == 409, "{k}");
    }
    // a source that is staged and then trashed
    api(&host, &json!({"tag":"create","provider":"codex","session":"n-t","operation":"t","project":"demo"})).await?;
    let r = handoff_call(&host, rv_stage(0, json!(["n-a", "n-t"]), "fixture")).await?;
    ensure!(r.0 == 200, "{r:?}");
    soon(
        &host,
        &json!({"tag":"trash","session":"n-t","operation":"away"}),
    )
    .await?;
    let before = rv_others(&host).await?;
    let r = handoff_call(&host, rv_send("op", "carry", 1)).await?;
    println!("RV trashed source at send {r:?}");
    ensure!(r.0 == 409 && rv_others(&host).await?.len() == before.len());
    // slash and stale revision
    ensure!(handoff_call(&host, rv_send("op", " /status", 1)).await?.0 == 409);
    ensure!(handoff_call(&host, rv_send("op", "carry", 0)).await?.0 == 409);
    // rollback names it
    println!("RV rollback {}", older(root.path())?);
    ensure!(older(root.path())?.contains("n-a"));
    // resume without delivery, then cancel and use the source again
    ensure!(
        handoff_call(
            &host,
            json!({"action":"resume","session":"n-a","revision":1})
        )
        .await?
        .0 == 409
    );
    ensure!(api(&host, &more("blocked")).await.is_err());
    ensure!(
        handoff_call(
            &host,
            json!({"action":"stage","session":"n-a","revision":1,"sources":[]})
        )
        .await?
        .0 == 200
    );
    api(&host, &more("free")).await?;
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn rv_handoff_to_held_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = accounts::pair(root.path(), false)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["projects"] = json!([{"name":"demo","machine":"fixture","source_path":"/source"}]);
    v["account"]["policy"]["limits"]["sessions_at_once"] = json!(4);
    v["account"]["policy"]["first_start_ms"] = json!(1);
    for o in [
        "fork",
        "fork_target",
        "session_replace",
        "session_options",
        "create_context",
        "folders",
        "trash",
        "access_modes",
    ] {
        v[o] = json!(true);
    }
    fs::write(&cfg, v.to_string())?;
    // n-a must go to the first account explicitly
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let mut c = projects::create("n-a");
    c["mode"] = json!("read-only");
    accounts::scoped(&host, UUID, &c).await?;
    let id = loop {
        let f = read(&mut ws).await?;
        if f["command"]["command"] == "adapter_request" {
            break f["command"]["request_id"].clone();
        }
    };
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    send(
        &mut ws,
        json!({"type":"snapshot","worker":snapshot(&start)}),
    )
    .await?;
    event(&mut ws, 1, mode("read-only")).await?;
    event(
        &mut ws,
        2,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
    )
    .await?;
    event(&mut ws, 3, json!({"event":"status","state":"running"})).await?;
    let prompt = workers::next(&mut ws, "prompt").await?;
    let mut seq = 3;
    answer(&mut ws, &mut seq, &prompt["command_id"], "ANSWER").await?;
    ends(&mut ws, &mut seq, &prompt["command_id"]).await?;
    until(&host, "n-a", |s| {
        s["last"] == seq && s["activity"] == "idle"
    })
    .await?;
    let r = handoff_call(&host, rv_stage(0, json!(["n-a"]), "other")).await?;
    ensure!(r.0 == 200, "{r:?}");
    let r = handoff_call(&host, rv_send("op", "carry", 1)).await?;
    println!("RV held handoff {r:?}");
    ensure!(r.0 == 200, "{r:?}");
    let d = serde_json::from_str::<Value>(&r.1)?["destination"]
        .as_str()
        .unwrap()
        .to_owned();
    // The checkout may be prepared, but no worker starts.
    let end = tokio::time::Instant::now() + Duration::from_millis(3000);
    while let Ok(f) = tokio::time::timeout_at(end, read(&mut ws)).await {
        let Ok(f) = f else { break };
        println!("RV held wire {}", f["command"]["command"]);
        ensure!(f["frame"]["type"] != "core_command", "{f}");
        if f["command"]["command"] == "adapter_request" {
            reply(
                &mut ws,
                f["command"]["request_id"].clone(),
                &format!("/worktrees/{d}"),
                true,
            )
            .await?;
        }
    }
    let page = api_reading(&host, &json!({"tag":"history","session":d}), "handoff").await?;
    println!(
        "RV held page start {} mode {} account {}",
        page["summary"]["start"], page["summary"]["mode"], page["summary"]["fork_account"]
    );
    ensure!(
        page["summary"]["fork_account"] == "other"
            && page["items"][0]["text"] == "carry"
            && page["summary"]["mode"] == "read-only"
    );
    // A handoff from the first account's own path to a foreign one is refused by a scoped fork
    let mut f = fork("n-l", None);
    f["target"] = json!({"linked":true,"provider":"codex","account":"other","project":"demo"});
    ensure!(
        accounts::scoped(&host, UUID, &f).await.is_err(),
        "scoped path crossed the account"
    );
    f["target"] = json!({"provider":"codex","account":"other"});
    ensure!(
        api(&host, &f).await.is_err(),
        "native fork crossed the account"
    );
    // continue here
    ensure!(
        handoff_call(
            &host,
            json!({"action":"resume","session":"n-a","revision":1})
        )
        .await?
        .0 == 200
    );
    soon(&host, &more("again")).await?;
    let p = workers::next(&mut ws, "prompt").await?;
    ensure!(
        p["session_id"] == "n-a" && p["content"][0]["text"] == "again",
        "{p}"
    );
    // The very first send is repeated late: same receipt, nothing new
    let n = rv_others(&host).await?.len();
    let r = handoff_call(&host, rv_send("op", "carry", 1)).await?;
    ensure!(
        r.0 == 200 && serde_json::from_str::<Value>(&r.1)?["destination"] == d,
        "late repeat {r:?}"
    );
    ensure!(rv_others(&host).await?.len() == n);
    quiet(&mut ws).await?;
    host.stop().await
}
async fn rv_tools(host: &Process, q: Value) -> Result<Value> {
    let (c, b) = host
        .request(
            "/v1/session-tools",
            Some(&q.to_string()),
            &format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n"),
        )
        .await?;
    ensure!(c == 200, "{c} {b}");
    Ok(serde_json::from_str(&b)?)
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn rv_copy_keeps_the_call_switch() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = setup(root.path())?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v["agent_calls"] = json!({"mode":"tasks"});
    v["settings_agents"] = json!(true);
    v["session_tools"] = json!(true);
    fs::write(&cfg, v.to_string())?;
    let db = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
    let original = json!({"session":"n-a","provider":"codex","base":0,"revision":1,"rules":{
       "memory_tools":false,"memory_recall":false,"codex_preset":"astra-6-3-medium",
       "antigravity_preset":"gemini-neon-high","preferred":"antigravity","targets":["codex","antigravity"]
    }});
    db.write_with(|tx|{
        tx.execute_batch("CREATE TABLE IF NOT EXISTS service_session_tools(session TEXT PRIMARY KEY, policy TEXT NOT NULL) STRICT;")?;
        tx.execute("INSERT INTO service_session_tools VALUES('n-a',?)",[original.to_string()])?;
        Ok(())
    })?;
    drop(db);
    let (host, ..) = rv_ready_with(root.path(), "read-only", cfg).await?;
    let mut p = rv_tools(&host, json!({"session":"n-a"})).await?;
    let rules = all_limits()["rules"].clone();
    p["rules"] = rules.clone();
    assert_eq!(
        rv_tools(&host, json!({"session":"n-a","change":p})).await?["revision"],
        2
    );
    api(&host, &fork("n-native", None)).await?;
    let mut targeted = fork("n-targeted", Some("ANSWER"));
    targeted["target"] = json!({"provider":"codex","account":"fixture","project":"demo"});
    api(&host, &targeted).await?;
    let mut l = fork("n-linked", None);
    l["target"] = json!({"linked":true,"provider":"codex","account":"fixture","project":"demo","inherit":true});
    api(&host, &l).await?;
    l["operation"] = json!("copy-clean");
    l["session"] = json!("n-clean");
    l["target"]["inherit"] = json!(false);
    api(&host, &l).await?;
    l["session"] = json!("n-earlier");
    l["operation"] = json!("earlier");
    l["target"]["before"] = json!(6);
    api(&host, &l).await?;
    let mut context = projects::create("n-context");
    context["sources"] = json!(["n-a"]);
    api(&host, &context).await?;
    let (c, b) = handoff_call(&host, rv_stage(0, json!([]), "fixture")).await?;
    ensure!(c == 200, "{b}");
    let (c, b) = handoff_call(&host, rv_send("op", "carry", 1)).await?;
    ensure!(c == 200, "{b}");
    let d = serde_json::from_str::<Value>(&b)?["destination"]
        .as_str()
        .unwrap()
        .to_owned();
    for s in [
        "n-native",
        "n-targeted",
        "n-linked",
        "n-clean",
        "n-earlier",
        "n-context",
        &d,
    ] {
        let row = rv_tools(&host, json!({"session":s})).await?;
        assert_eq!(row["rules"], rules, "{s}");
        assert_eq!(row["revision"], 1);
        assert_eq!(
            history(&host, s).await?["summary"]["mode"],
            all_limits()["mode"],
            "{s}"
        );
    }
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn late_handoff_after_restaging_keeps_first_receipt() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, ..) = rv_ready(root.path(), "read-only").await?;
    let stage = |revision| rv_stage(revision, json!(["n-a"]), "fixture");
    assert_eq!(handoff_call(&host, stage(0)).await?.0, 200);
    let send = rv_send("first", "carry", 1);
    let first = handoff_call(&host, send.clone()).await?;
    assert_eq!(first.0, 200);
    assert_eq!(
        handoff_call(
            &host,
            json!({"action":"resume","session":"n-a","revision":1})
        )
        .await?
        .0,
        200
    );
    assert_eq!(handoff_call(&host, stage(1)).await?.0, 200);
    assert_eq!(handoff_call(&host, send).await?, first);
    assert_eq!(
        handoff_call(&host, rv_send("first", "changed", 1)).await?.0,
        409
    );
    assert_eq!(
        handoff_call(&host, rv_send("first", "carry", 2)).await?.0,
        409
    );
    assert_eq!(rv_others(&host).await?.len(), 1);
    assert_eq!(
        handoff_call(&host, rv_send("second", "later", 2)).await?.0,
        200
    );
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn cross_provider_replace_without_history_retains_limits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = accounts::placements(root.path(), false, "antigravity")?;
    let mut config: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    config["agent_calls"] = json!({"mode":"tasks"});
    config["projects"] = json!([{"name":"demo","machine":"fixture","source_path":"/source"}]);
    config["account"]["policy"]["first_start_ms"] = json!(1);
    for key in [
        "fork",
        "fork_target",
        "session_replace",
        "session_options",
        "create_context",
        "access_modes",
        "settings_agents",
        "session_tools",
    ] {
        config[key] = json!(true);
    }
    fs::write(&cfg, config.to_string())?;
    let (host, ..) = rv_ready_with(root.path(), "read-only", cfg).await?;
    let mut source = rv_tools(&host, json!({"session":"n-a"})).await?;
    source["rules"] = json!({"enabled":false,"targets":["antigravity"],"per_turn":4});
    rv_tools(&host, json!({"session":"n-a","change":source})).await?;
    let mut stage = rv_stage(0, json!([]), "other");
    stage["target"]["provider"] = json!("antigravity");
    stage["target"]["inherit"] = json!(false);
    assert_eq!(handoff_call(&host, stage).await?.0, 200);
    let (code, body) = handoff_call(&host, rv_send("switch", "carry", 1)).await?;
    assert_eq!(code, 200, "{body}");
    let reply: Value = serde_json::from_str(&body)?;
    let session = reply["destination"].as_str().context("destination")?;
    let row = rv_tools(&host, json!({"session":session})).await?;
    assert_eq!(row["provider"], "antigravity");
    assert_eq!(row["rules"], source["rules"]);
    assert_eq!(history(&host, session).await?["summary"]["mode"], "plan");
    host.stop().await
}

fn all_limits() -> Value {
    json!({"mode":"read-only","rules":{
        "enabled":false,"self_calls":false,"targets":["codex","antigravity"],"per_turn":4,
        "memory_tools":false,"memory_recall":false,"preferred":"antigravity",
        "codex_preset":"astra-6-3-medium","antigravity_preset":"gemini-neon-high"
    }})
}

// New command kinds and new fields on creation paths require an explicit
// inheritance decision. The exercised cases above also check the resulting
// session rows. Agent-created children are exercised in gateway.rs.
#[test]
fn creation_and_limit_inventory() {
    use service::generated::{Handoff, HandoffAction, Request::*};
    let Handoff {
        session: _,
        action,
        revision: _,
        operation: _,
        text: _,
        target: _,
        machine: _,
        sources: _,
    } = serde_json::from_value(rv_send("replace", "continue", 1)).unwrap();
    let creates = match action {
        HandoffAction::Send => true,
        HandoffAction::Stage | HandoffAction::Read | HandoffAction::Resume => false,
    };
    assert!(creates);
    let policy = all_limits();
    assert_eq!(policy["mode"], "read-only");
    assert_eq!(policy["rules"].as_object().unwrap().len(), 9);
    let classify = |q: &service::generated::Request| match q {
        Create(c) => {
            let service::generated::Create {
                title: _,
                tag: _,
                agent: _,
                sources,
                operation: _,
                session: _,
                provider: _,
                project: _,
                first: _,
                model: _,
                effort: _,
                mode: _,
            } = c;
            if sources.is_some() {
                "linked context"
            } else {
                "fresh or agent child"
            }
        }
        Fork(f) => {
            let service::generated::Fork {
                tag: _,
                operation: _,
                source: _,
                session: _,
                message: _,
                target,
            } = f;
            if let Some(service::generated::ForkTarget {
                agent: _,
                before: _,
                provider: _,
                account: _,
                project: _,
                linked,
                inherit: _,
                model: _,
                effort: _,
            }) = target
            {
                if *linked == Some(true) {
                    "linked copy or hand-over"
                } else {
                    "targeted native fork"
                }
            } else {
                "native fork"
            }
        }
        ClearConversation(_) | SaveDraft(_) | DropDraft(_) | Drafts(_) | SendNow(_) | Clear(_)
        | Pause(_) | Mute(_) | Hibernate(_) | Info(_) | Trash(_) | Restore(_) | RestoreShown(_)
        | Rename(_) | SetOption(_) | Steer(_) | EndAnyway(_) | EndWorker(_) | Dismiss(_)
        | Reevaluate(_) | ReadReply(_) | Resume(_) | Prompt(_) | Withdraw(_) | Replace(_)
        | Reorder(_) | Stop(_) | Approve(_) | Lookup(_) | ListSessions(_) | History(_)
        | Reasons(_) => "no new session",
    };
    let mut link = fork("n-link", None);
    link["target"] = json!({"linked":true,"inherit":false});
    let mut native = fork("n-target", Some("answer"));
    native["target"] = json!({"provider":"codex","account":"fixture"});
    let mut context = projects::create("n-context");
    context["sources"] = json!(["n-a"]);
    for (request, name) in [
        (projects::create("n-fresh"), "fresh or agent child"),
        (context, "linked context"),
        (fork("n-plain", None), "native fork"),
        (native, "targeted native fork"),
        (link, "linked copy or hand-over"),
    ] {
        assert_eq!(classify(&serde_json::from_value(request).unwrap()), name);
    }
}
