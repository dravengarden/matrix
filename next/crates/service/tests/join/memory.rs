//! Staged service with a synthetic Machine and memory home.
use super::*;

fn journal(root: &Path) -> Result<Journal> {
    Journal::open(&root.join("ledger"), &root.join("witness"))
}

struct MemoryWorker {
    cfg: PathBuf,
    host: Process,
    key: PathBuf,
    enc: String,
    ws: Socket,
    start: Value,
    prompt: Value,
}

async fn tools_only(root: &Path) -> Result<MemoryWorker> {
    worker(root, json!({"memory_tools":true}), |v| {
        v["memory_home"] = json!("fixture");
    })
    .await
}

async fn worker(root: &Path, on: Value, set: impl FnOnce(&mut Value)) -> Result<MemoryWorker> {
    let cfg = config(root)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    for field in ["settings_agents", "session_tools", "session_memory"] {
        v[field] = json!(true)
    }
    set(&mut v);
    v["agent_calls"] = json!({"mode":"tasks"});
    fs::write(&cfg, v.to_string())?;
    let mut policy = on;
    policy["provider"] = json!("codex");
    policy["revision"] = json!(1);
    journal(root)?.write_with(|tx|{
        tx.execute_batch("CREATE TABLE IF NOT EXISTS service_agent_defaults(owner TEXT NOT NULL,provider TEXT NOT NULL,policy BLOB NOT NULL,PRIMARY KEY(owner,provider)) STRICT;")?;
        tx.execute("INSERT INTO service_agent_defaults VALUES('person','codex',?)",[serde_json::to_vec(&policy)?])?;
        Ok(())
    })?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    gateway::grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    Ok(MemoryWorker {
        cfg,
        host,
        key,
        enc,
        ws,
        start,
        prompt,
    })
}

fn memory_query(id: &str, s: &str, agent: Value, path: &str) -> Message {
    let mut e = json!({"event":"memory_relay_request","request_id":id,"session_id":s,"request":{"path":path,"body":"{}"}});
    if !agent.is_null() {
        e["agent_no"] = agent;
    }
    Message::Text(json!({"type":"event","event":e}).to_string().into())
}
fn memory_response(id: &Value, body: &str) -> Message {
    Message::Text(json!({"type":"event","event":{"event":"memory_relay_response","request_id":id,"response":{"status":200,"body":body}}}).to_string().into())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn memory_scope_and_revocation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    for field in [
        "settings_agents",
        "session_tools",
        "session_memory",
        "trash",
    ] {
        v[field] = json!(true)
    }
    v["memory_home"] = json!("fixture");
    v["agent_calls"] = json!({"mode":"tasks"});
    fs::write(&cfg, v.to_string())?;
    journal(root.path())?.write_with(|tx|{
        tx.execute_batch("CREATE TABLE IF NOT EXISTS service_agent_defaults(owner TEXT NOT NULL,provider TEXT NOT NULL,policy BLOB NOT NULL,PRIMARY KEY(owner,provider)) STRICT;")?;
        tx.execute("INSERT INTO service_agent_defaults VALUES('person','codex',?)",[serde_json::to_vec(&json!({"provider":"codex","revision":1,"memory_tools":true,"memory_recall":true}))?])?;
        Ok(())
    })?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let g = gateway::grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    let first_prompt = workers::ready(&mut ws, &start, "w").await?;
    let tid = &first_prompt["command_id"];
    event(
        &mut ws,
        2,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
    )
    .await?;
    event(
        &mut ws,
        3,
        json!({"event":"turn_started","turn_id":tid,"command_id":tid}),
    )
    .await?;
    event(
        &mut ws,
        4,
        json!({"event":"turn_ended","turn_id":tid,"stop_reason":"EndTurn"}),
    )
    .await?;
    let me = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    // A child of this session is an agent's session: it gets no memory of the person.
    let child = gateway::start_memory_child(&mut ws, &g).await?;
    for (s, agent, path) in [
        ("n-none", json!(1), "/mcp"),
        (child.as_str(), json!(1), "/mcp"),
        (child.as_str(), Value::Null, "/v1/context"),
        ("n-a", json!(2), "/mcp"),
        ("n-a", json!(0), "/mcp"),
        ("n-a", json!(1), "/v1/../x"),
        ("n-a", json!(1), "/health"),
    ] {
        ws.send(memory_query("q", s, agent.clone(), path)).await?;
        let a = gateway::control(&mut ws).await?;
        ensure!(
            a["command"] == "memory_relay_reply" && a["response"]["status"] == 403,
            "{s} {agent} {path} {a}"
        );
    }
    // an answer with a made-up number, then a doubled one
    ws.send(memory_query("one", "n-a", json!(1), "/mcp"))
        .await?;
    let q = gateway::control(&mut ws).await?;
    ensure!(
        q["command"] == "memory_relay" && q["identity"]["session"] == "n-a",
        "{q}"
    );
    ws.send(memory_response(&json!("one"), "FAKE")).await?;
    ws.send(memory_response(&q["request_id"], "REAL")).await?;
    ws.send(memory_response(&q["request_id"], "AGAIN")).await?;
    let a = gateway::control(&mut ws).await?;
    ensure!(
        a["request_id"] == "one" && a["response"]["body"] == "REAL",
        "{a}"
    );
    // agent edits
    let token = admin(&cfg, "issue", "session", "n-a").await?;
    let edit = |rev: u64, rules: Value| {
        json!({"session":"n-a","change":{"session":"n-a","provider":"codex","base":1,"revision":rev,"rules":rules}}).to_string()
    };
    let bearer = format!("Authorization: Bearer {token}\r\n");
    ensure!(
        host.request(
            "/v1/session-tools",
            Some(&edit(0, json!({"memory_tools":true}))),
            &bearer
        )
        .await?
        .0 == 403
    );
    // switched off while the answer is on its way: it never arrives
    ws.send(memory_query("two", "n-a", json!(1), "/mcp"))
        .await?;
    let q = gateway::control(&mut ws).await?;
    ensure!(
        host.request(
            "/v1/session-tools",
            Some(&edit(0, json!({"memory_tools":false}))),
            &me
        )
        .await?
        .0 == 200
    );
    ws.send(memory_response(&q["request_id"], "SECRET")).await?;
    let a = gateway::control(&mut ws).await?;
    ensure!(
        a["response"]["status"] == 403 && !a.to_string().contains("SECRET"),
        "{a}"
    );
    ws.send(memory_query("three", "n-a", json!(1), "/mcp"))
        .await?;
    ensure!(gateway::control(&mut ws).await?["response"]["status"] == 403);
    ws.send(memory_query("four", "n-a", json!(1), "/v1/context"))
        .await?;
    let q = gateway::control(&mut ws).await?;
    ensure!(q["command"] == "memory_relay", "recall stays on: {q}");
    // into the Trash while the answer is on its way
    api(
        &host,
        &json!({"tag":"trash","session":"n-a","operation":"bin"}),
    )
    .await?;
    ws.send(memory_response(&q["request_id"], "SECRET")).await?;
    let mut a = Value::Null;
    while let Ok(Some(Ok(m))) = timeout(Duration::from_millis(2500), ws.next()).await {
        let t = m.to_text()?;
        if t.contains("memory_relay_reply") {
            a = serde_json::from_str::<Value>(t)?["command"].clone();
            break;
        }
    }
    assert_eq!(a["request_id"], "four");
    assert_eq!(a["response"]["status"], 403);
    assert!(!a.to_string().contains("SECRET"));
    host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn memory_flood_old_line_and_other_owner() -> Result<()> {
    let root = tempfile::tempdir()?;
    let MemoryWorker {
        cfg,
        mut host,
        key,
        enc,
        mut ws,
        start,
        prompt,
    } = tools_only(root.path()).await?;
    // Only tools were granted at launch.
    ws.send(memory_query("r", "n-a", json!(1), "/v1/context"))
        .await?;
    ensure!(gateway::control(&mut ws).await?["response"]["status"] == 403);
    let mut first = Value::Null;
    let mut refused = 0;
    for n in 0..40 {
        ws.send(memory_query(&format!("f{n}"), "n-a", json!(1), "/mcp"))
            .await?;
        let a = gateway::control(&mut ws).await?;
        if a["command"] == "memory_relay" {
            if first.is_null() {
                first = a["request_id"].clone();
            }
        } else {
            ensure!(a["response"]["status"] == 503, "{a}");
            refused += 1;
        }
    }
    assert_eq!(refused, 8);
    // work continues with all places taken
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
    timeout(Duration::from_secs(5), async {
        while api(
            &host,
            &json!({"tag":"prompt","session":"n-a","operation":"go","text":"go"}),
        )
        .await
        .is_err()
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    let p = workers::next(&mut ws, "prompt").await?;
    ensure!(p["content"][0]["text"] == "go");
    // a new line of the Machine: an answer to a question of the old line counts for nothing
    drop(ws);
    let mut alive = snapshot(&start);
    alive["last_runtime_seq"] = json!(3);
    let mut ws = workers::inventory(&host, &key, &enc, alive).await?;
    ws.send(memory_response(&first, "OLD")).await?;
    let mut old = false;
    while let Ok(Some(Ok(m))) = timeout(Duration::from_millis(1500), ws.next()).await {
        if m.to_text()?.contains("OLD") {
            old = true
        }
    }
    ensure!(!old, "answer of the old line passed");
    host.child.kill().await?;
    drop(ws);
    journal(root.path())?.write_with(|tx| {
        let raw: Vec<u8> = tx.query_row(
            "SELECT registration FROM service_sessions WHERE session='n-a'",
            [],
            |r| r.get(0),
        )?;
        let s = String::from_utf8(raw)?;
        let t = s.replace("\"Person\":\"person\"", "\"Person\":\"someone\"");
        ensure!(s != t);
        tx.execute(
            "UPDATE service_sessions SET registration=? WHERE session='n-a'",
            [t.into_bytes()],
        )?;
        Ok(())
    })?;
    host = Process::start(&cfg).await?;
    let mut alive = snapshot(&start);
    alive["last_runtime_seq"] = json!(3);
    let mut ws = workers::inventory(&host, &key, &enc, alive).await?;
    ws.send(memory_query("z", "n-a", json!(1), "/mcp")).await?;
    let mut answer = Value::Null;
    while let Ok(Some(Ok(m))) = timeout(Duration::from_millis(2500), ws.next()).await {
        let t = m.to_text()?;
        if t.contains("memory_relay") {
            answer = serde_json::from_str::<Value>(t)?["command"].clone();
            break;
        }
    }
    assert_eq!(answer["request_id"], "z");
    assert_eq!(answer["response"]["status"], 403);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn memory_requires_the_running_workers_grant() -> Result<()> {
    let root = tempfile::tempdir()?;
    let MemoryWorker {
        cfg,
        mut host,
        key,
        enc,
        ws,
        start,
        ..
    } = tools_only(root.path()).await?;
    assert_eq!(start["session"]["extensions"]["memory_recall"], false);
    host.child.kill().await?;
    drop(ws);
    // Simulate a later verified policy change with the service offline.
    // A running worker keeps its original tools-only launch.
    journal(root.path())?.write_with(|tx|{
        assert_eq!(tx.execute("UPDATE service_agent_defaults SET policy=? WHERE owner='person' AND provider='codex'",[serde_json::to_vec(&json!({"provider":"codex","revision":2,"memory_tools":true,"memory_recall":true}))?])?,1);
        Ok(())
    })?;
    let host = Process::start(&cfg).await?;
    let mut alive = snapshot(&start);
    alive["generation"] = start["session"]["generation"].clone();
    let mut ws = workers::inventory(&host, &key, &enc, alive).await?;
    gateway::grant(&mut ws).await?;
    ws.send(memory_query("recall", "n-a", json!(1), "/v1/context"))
        .await?;
    let denied = gateway::control(&mut ws).await?;
    assert_eq!(denied["response"]["status"], 403, "{denied}");
    ws.send(memory_query("tools", "n-a", json!(1), "/mcp"))
        .await?;
    let query = gateway::control(&mut ws).await?;
    assert_eq!(query["command"], "memory_relay");
    ws.send(memory_response(&query["request_id"], "allowed"))
        .await?;
    let answer = gateway::control(&mut ws).await?;
    assert_eq!(answer["request_id"], "tools");
    assert_eq!(answer["response"]["body"], "allowed");
    host.stop().await
}

/// A memory backend which answers with what it was asked.
async fn backend() -> Result<(
    std::net::SocketAddr,
    tokio::sync::mpsc::UnboundedReceiver<(String, String, Value)>,
    tokio::task::JoinHandle<()>,
)> {
    let (told, asked) = tokio::sync::mpsc::unbounded_channel();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let at = listener.local_addr()?;
    let app = axum::Router::new().fallback(
        move |uri: axum::http::Uri, headers: axum::http::HeaderMap, body: String| {
            let told = told.clone();
            async move {
                let given = |name: &str| {
                    let value = headers.get(name).and_then(|v| v.to_str().ok());
                    value.unwrap_or_default().to_owned()
                };
                let binding = serde_json::from_str(&given("x-zion-binding")).unwrap_or_default();
                let _ = told.send((uri.path().to_owned(), given("authorization"), binding));
                body
            }
        },
    );
    let run = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((at, asked, run))
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn memory_backend_on_this_host_needs_no_home_machine() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (at, mut asked, run) = backend().await?;
    let file = root.path().join("memory-codex.json");
    let token = "b".repeat(40);
    fs::write(
        &file,
        json!({"schema":1,"provider":"codex","endpoint":format!("http://{at}"),"token":token,
            "projects":[{"workspace":"demo","machine":"old-name","project":"shared-demo"}]})
        .to_string(),
    )?;
    fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    let MemoryWorker {
        host,
        mut ws,
        start,
        ..
    } = worker(
        root.path(),
        // No choice of the person: the operator's values count.
        json!({}),
        |v| {
            v["memory_defaults"] = json!({"codex":{"tools":true,"recall":true}});
            // The backend goes before a home Machine, which would answer 503.
            v["memory_home"] = json!("fixture");
            v["memory_backend"] =
                json!({"bindings":{"codex":file},"machines":{"fixture":"old-name"}});
        },
    )
    .await?;
    assert_eq!(start["session"]["extensions"]["memory_tools"], true);
    assert_eq!(start["session"]["extensions"]["memory_recall"], true);
    for (id, path) in [
        ("recall", "/v1/context"),
        ("learn", "/v1/observe"),
        ("tool", "/mcp"),
    ] {
        let mut ask = json!({"type":"event","event":{"event":"memory_relay_request",
            "request_id":id,"session_id":"n-a","request":{"path":path}}});
        ask["event"]["request"]["body"] = json!(r#"{"binding":{"project":"other"},"payload":1}"#);
        ws.send(Message::Text(ask.to_string().into())).await?;
        let a = gateway::control(&mut ws).await?;
        assert_eq!(a["command"], "memory_relay_reply", "{a}");
        assert_eq!(
            (&a["request_id"], &a["response"]["status"]),
            (&json!(id), &json!(200))
        );
        let (to, secret, binding) = asked.recv().await.context("no question")?;
        assert_eq!((to.as_str(), secret), (path, format!("Bearer {token}")));
        assert_eq!(
            binding,
            json!({"project":"shared-demo","machine":"old-name","session":"n-a"})
        );
        let body: Value = serde_json::from_str(a["response"]["body"].as_str().context("body")?)?;
        // The worker cannot choose another project.
        if path != "/mcp" {
            assert_eq!(body["binding"], binding);
        }
        ensure!(
            !a.to_string().contains(&token),
            "credential left the service"
        );
    }
    // Another session never reaches the backend.
    ws.send(memory_query("x", "n-none", json!(1), "/mcp"))
        .await?;
    assert_eq!(gateway::control(&mut ws).await?["response"]["status"], 403);
    ensure!(asked.try_recv().is_err(), "a refused question was asked");
    // The backend goes away: an answer at once, and work goes on.
    run.abort();
    let _ = run.await;
    let began = std::time::Instant::now();
    ws.send(memory_query("gone", "n-a", json!(1), "/v1/context"))
        .await?;
    let a = gateway::control(&mut ws).await?;
    assert_eq!(a["response"]["status"], 503, "{a}");
    ensure!(began.elapsed() < Duration::from_secs(4), "outage was slow");
    // The route for a session's own choice knows the operator's values: the
    // same again is no choice, and back on needs a fresh sign-in.
    let me = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (code, list) = host.request("/v1/projects", None, &me).await?;
    let list: Value = serde_json::from_str(&list)?;
    assert_eq!(code, 200);
    assert_eq!(
        list["memory_configured"],
        json!({"codex":{"tools":true,"recall":true}})
    );
    let both = json!({"memory_tools":true,"memory_recall":true});
    let off = json!({"memory_tools":false,"memory_recall":false});
    for (revision, rules, status) in [(0, both, 200), (1, off, 200), (2, json!({}), 428)] {
        let change = json!({"session":"n-a","change":{"session":"n-a","provider":"codex",
            "base":1,"revision":revision,"rules":rules}});
        let (code, body) = host
            .request("/v1/session-tools", Some(&change.to_string()), &me)
            .await?;
        assert_eq!(code, status, "{body}");
        assert!(!body.contains("\"memory_tools\":true"), "{body}");
    }
    host.stop().await
}
