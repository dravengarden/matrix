use super::*;
pub(super) fn config(root: &Path) -> Result<PathBuf> {
    let path = prepare(root)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["projects"] = json!([{"name":"demo","machine":"fixture","source_path":"/source"}]);
    fs::write(&path, cfg.to_string())?;
    Config::read(&path)?;
    Ok(path)
}
pub(super) fn create(s: &str) -> Value {
    json!({"tag":"create","provider":"codex","session":s,"operation":"one","project":"demo","first":"keep"})
}
pub(super) async fn request(ws: &mut Socket, s: &str) -> Result<Value> {
    let frame = read(ws).await?;
    let cmd = &frame["command"];
    assert_eq!(cmd["command"], "adapter_request", "{frame}");
    assert_eq!(cmd["adapter"], "workspace");
    let mut payload = cmd["payload"].clone();
    assert!(
        payload
            .as_object_mut()
            .unwrap()
            .remove("operation")
            .unwrap()
            .as_str()
            .unwrap()
            .starts_with("worktree-")
    );
    assert_eq!(
        payload,
        json!({"root":"/source","session_id":s,"base_session_id":null})
    );
    Ok(cmd["request_id"].clone())
}
pub(super) async fn reply(ws: &mut Socket, id: Value, path: &str, isolated: bool) -> Result<()> {
    prepared(ws, id, path, isolated, true).await
}
async fn prepared(
    ws: &mut Socket,
    id: Value,
    path: &str,
    isolated: bool,
    created: bool,
) -> Result<()> {
    let body = json!({"type":"event","event":{"event":"adapter_response","request_id":id,"accepted":true,"payload":{"source_path":"/source","path":path,"created":created,"revision":"abc","upstream_ref":null,"isolated":isolated}}});
    ws.send(Message::Text(body.to_string().into())).await?;
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn display_names_reach_the_page_beside_the_ids() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let names = json!({"machines":{"fixture":"studio"},"accounts":{"fixture":"Main account"}});
    cfg["display_names"] = names.clone();
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, body) = host.request("/v1/projects", None, &headers).await?;
    assert_eq!(status, 200, "{body}");
    let body: Value = serde_json::from_str(&body)?;
    assert_eq!(body["display_names"], names);
    assert_eq!(body["projects"][0]["machine"], "fixture");
    assert_eq!(body["accounts"][0]["scope"], "fixture");
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn projects_bind_before_start() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let host = Process::start(&cfg).await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, body) = host.request("/v1/projects", None, &headers).await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body)?,
        json!({"prompt_holds":true,"delegated":true,"answer_position":true,"projects":[{"name":"demo","machine":"fixture"}],"accounts":[{"scope":"fixture","provider":"codex","machine":"fixture"}]})
    );
    let token = admin(&cfg, "issue", "host", "fixture").await?;
    assert_eq!(
        host.request(
            "/v1/projects",
            None,
            &format!("Authorization: Bearer {token}\r\n")
        )
        .await?
        .0,
        403
    );
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let q = create("n-a");
    let mut wrong = q.clone();
    wrong.as_object_mut().unwrap().remove("project");
    assert!(api(&host, &wrong).await.is_err());
    let (code, body) = host
        .request(
            "/accounts/fixture/v1/commands",
            Some(&q.to_string()),
            &headers,
        )
        .await?;
    assert_eq!(code, 200, "{body}");
    let id = request(&mut ws, "n-a").await?;
    api(&host, &q).await?;
    wrong["project"] = json!("other");
    assert!(api(&host, &wrong).await.is_err());
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let start = read(&mut ws).await?;
    assert_eq!(
        start["frame"]["command"]["session"]["cwd"], "/worktrees/n-a",
        "{start}"
    );
    let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
    assert_eq!(page["summary"]["project"], "demo");
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn refused_or_shared_checkout_never_launches() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    for session in ["n-denied", "n-source", "n-foreign", "n-shared"] {
        let q = create(session);
        api(&host, &q).await?;
        let id = request(&mut ws, session).await?;
        if session == "n-denied" {
            let body = json!({"type":"event","event":{"event":"adapter_response","request_id":id,"accepted":false,"detail":"no Git branch"}});
            ws.send(Message::Text(body.to_string().into())).await?;
        } else {
            let path = match session {
                "n-source" => "/source",
                "n-foreign" => "/worktrees/n-other",
                _ => "/worktrees/n-shared",
            };
            reply(&mut ws, id, path, session != "n-shared").await?;
        }
        let history = json!({"tag":"history","session":session});
        timeout(Duration::from_secs(4), async {
            loop {
                let page = api(&host, &history).await?;
                let state = &page["summary"]["start"];
                if state["reason"].as_str().is_some_and(|s| {
                    s.contains(if session == "n-denied" {
                        "no Git branch"
                    } else {
                        "isolated Git"
                    })
                }) {
                    assert_eq!(state["tag"], "held");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        api(&host, &q).await?;
    }
    host.stop().await?;
    let host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-ok")).await?;
    let id = request(&mut ws, "n-ok").await?;
    reply(&mut ws, id, "/worktrees/n-ok", true).await?;
    assert_eq!(
        read(&mut ws).await?["frame"]["command"]["session"]["cwd"],
        "/worktrees/n-ok"
    );
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn interrupted_checkout_is_held() -> Result<()> {
    interrupted(true).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_line_cannot_launch_in_an_existing_tree() -> Result<()> {
    interrupted(false).await
}

async fn interrupted(kill: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let lost = request(&mut ws, "n-a").await?;
    drop(ws);
    if kill {
        host.child.kill().await?;
        host = Process::start(&cfg).await?;
    }
    let mut ws = online(&host, &key, &enc).await?;
    let id = request(&mut ws, "n-a").await?;
    assert_ne!(id, lost);
    reply(&mut ws, lost, "/wrong/n-a", true).await?;
    prepared(&mut ws, id, "/worktrees/n-a", true, false).await?;
    timeout(Duration::from_secs(3), async {
        loop {
            let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
            let start = &page["summary"]["start"];
            if start["tag"] == "held"
                && start["reason"]
                    .as_str()
                    .unwrap()
                    .contains("may be incomplete")
            {
                assert_eq!(page["items"][0]["text"], "keep");
                break;
            }
            if let Ok(frame) = timeout(Duration::from_millis(25), read(&mut ws)).await {
                anyhow::bail!(
                    "unexpected frame during hold {:?}",
                    frame?["frame"]["command"]["command"]
                );
            }
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    api(&host, &create("n-a")).await?;
    ensure!(
        timeout(Duration::from_millis(250), read(&mut ws))
            .await
            .is_err(),
        "unexpected launch or preparation"
    );
    host.stop().await?;
    let host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let ticket = ticket(&host).await?;
    let action = if kill { "use" } else { "fresh" };
    let choice = decision(action, &ticket);
    refused_before_checkout(&host, decision("retry", &ticket)).await?;
    api(&host, &choice).await?;
    api(&host, &choice).await?;
    let cwd = if kill {
        "/worktrees/n-a".to_string()
    } else {
        let frame = read(&mut ws).await?;
        let name = frame["command"]["payload"]["session_id"].as_str().unwrap();
        assert!(name.starts_with("n-") && name != "n-a");
        refused_before_checkout(&host, create(name)).await?;
        let cwd = format!("/worktrees/{name}");
        reply(&mut ws, frame["command"]["request_id"].clone(), &cwd, true).await?;
        cwd
    };
    let start = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(start["session"]["session_id"], "n-a");
    assert_eq!(start["session"]["cwd"], cwd);
    assert_eq!(
        workers::ready(&mut ws, &start, "w").await?["content"][0]["text"],
        "keep"
    );
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn recover_worktree_before_launch_and_keep_it_across_end() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let lost = request(&mut ws, "n-a").await?;
    host.child.kill().await?;
    let host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let id = request(&mut ws, "n-a").await?;
    assert_ne!(id, lost);
    reply(&mut ws, lost, "/wrong/n-a", true).await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(start["session"]["cwd"], "/worktrees/n-a");
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    let id = &prompt["command_id"];
    event(
        &mut ws,
        2,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
    )
    .await?;
    event(
        &mut ws,
        3,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    event(
        &mut ws,
        4,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    let history = json!({"tag":"history","session":"n-a"});
    timeout(Duration::from_secs(4), async {
        while api(&host, &history).await?["items"][0]["state"]["tag"] != "ended" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    api(
        &host,
        &json!({"tag":"end_worker","operation":"end","session":"n-a","attempt_id":id}),
    )
    .await?;
    let sleep = workers::next(&mut ws, "hibernate_session").await?;
    assert_eq!(sleep["expected_worker_epoch"], "w");
    let mut ended = snapshot(&start);
    ended["last_runtime_seq"] = json!(4);
    ended["state"] = json!("exited");
    ended["exit_detail"] = json!("hibernated");
    send(&mut ws, json!({"type":"snapshot","worker":ended})).await?;
    timeout(Duration::from_secs(4), async {
        while api(&host, &history).await?["summary"]["worker"]["state"] != "ended" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    host.stop().await?;
    let host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(
        &host,
        &json!({"tag":"resume","operation":"resume","session":"n-a"}),
    )
    .await?;
    let frame = read(&mut ws).await?;
    assert_eq!(
        frame["frame"]["command"]["session"]["cwd"], "/worktrees/n-a",
        "{frame}"
    );
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn two_sessions_never_share_a_worktree_even_when_replies_cross() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let first = request(&mut ws, "n-a").await?;
    api(&host, &create("n-b")).await?;
    let second = request(&mut ws, "n-b").await?;
    assert_ne!(first, second);
    reply(&mut ws, second, "/worktrees/n-b", true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(start["session"]["cwd"], "/worktrees/n-b");
    assert_eq!(start["session"]["session_id"], "n-b");
    reply(&mut ws, first, "/worktrees/n-a", true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(start["session"]["cwd"], "/worktrees/n-a");
    assert_eq!(start["session"]["session_id"], "n-a");
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn enabling_projects_does_not_move_legacy_sessions() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut q = create("n-before");
    q.as_object_mut().unwrap().remove("project");
    api(&host, &q).await?;
    host.stop().await?;
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["projects"] = json!([{"name":"demo","machine":"fixture","source_path":"/source"}]);
    fs::write(&cfg, settings.to_string())?;
    let host = Process::start(&cfg).await?;
    api(&host, &q).await?;
    assert!(api(&host, &create("n-before")).await.is_err());
    let mut ws = online(&host, &key, &enc).await?;
    let frame = read(&mut ws).await?;
    assert_eq!(
        frame["frame"]["command"]["session"]["cwd"], settings["account"]["cwd"],
        "{frame}"
    );
    host.stop().await
}

async fn ticket(host: &Process) -> Result<String> {
    timeout(Duration::from_secs(3), async {
        loop {
            let page = api(host, &json!({"tag":"history","session":"n-a"})).await?;
            if let Some(id) = page["summary"]["issue"]["input_id"]
                .as_str()
                .filter(|id| id.starts_with("worktree-"))
            {
                return Ok(id.to_owned());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?
}
async fn refused_before_checkout(host: &Process, request: Value) -> Result<()> {
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, body) = host
        .request(service::PATH, Some(&request.to_string()), &headers)
        .await?;
    assert_eq!(status, 409, "{body}");
    let error: Value = serde_json::from_str(&body)?;
    assert!(
        error["rule"]
            .as_str()
            .is_some_and(|s| s.starts_with("not accepted: "))
    );
    if request["tag"] == "reevaluate" {
        let lookup =
            json!({"tag":"lookup","session":request["session"],"operation":request["operation"]});
        let (status, body) = host
            .request(service::PATH, Some(&lookup.to_string()), &headers)
            .await?;
        assert_eq!(status, 409);
        assert_eq!(
            serde_json::from_str::<Value>(&body)?["rule"],
            "never accepted"
        );
    }
    Ok(())
}

fn decision(action: &str, id: &str) -> Value {
    json!({"tag":"reevaluate","session":"n-a","operation":action,"input_id":format!("{action}:{id}")})
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn failed_fetch_can_be_retried_by_a_person() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    let body = json!({"type":"event","event":{"event":"adapter_response","request_id":id,"accepted":false,"detail":"fetch from https://test.invalid/project failed: missing ref"}});
    ws.send(Message::Text(body.to_string().into())).await?;
    let id = ticket(&host).await?;
    api(
        &host,
        &json!({"tag":"prompt","operation":"two","session":"n-a","text":"second"}),
    )
    .await?;
    let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
    assert!(!page.to_string().contains("test.invalid"));
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    for item in page["items"].as_array().unwrap() {
        assert!(
            item["state"]["reason"]
                .as_str()
                .unwrap()
                .contains("missing ref"),
            "{page}"
        );
    }
    refused_before_checkout(&host, decision("use", &id)).await?;
    let q = decision("retry", &id);
    api(&host, &q).await?;
    let next = request(&mut ws, "n-a").await?;
    api(&host, &q).await?;
    reply(&mut ws, next, "/worktrees/n-a", true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(
        workers::ready(&mut ws, &start, "w").await?["content"][0]["text"],
        "keep"
    );
    host.stop().await
}
#[path = "gateway.rs"]
pub(super) mod gateway;
mod programs;

#[path = "live_controls.rs"]
mod live_controls;

#[tokio::test]
#[ignore = "staged Pack"]
async fn memory_relay_is_scoped_and_unavailability_does_not_block_work() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    for field in ["settings_agents", "session_tools", "session_memory"] {
        v[field] = json!(true)
    }
    v["memory_home"] = json!("fixture");
    v["agent_calls"] = json!({"mode":"reviews"});
    fs::write(&cfg, v.to_string())?;
    let db = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
    db.write_with(|tx|{
        tx.execute_batch("CREATE TABLE IF NOT EXISTS service_agent_defaults(owner TEXT NOT NULL,provider TEXT NOT NULL,policy BLOB NOT NULL,PRIMARY KEY(owner,provider)) STRICT;")?;
        tx.execute("INSERT INTO service_agent_defaults VALUES('person','codex',?)",[serde_json::to_vec(&json!({"provider":"codex","revision":1,"memory_tools":true,"memory_recall":true}))?])?;
        Ok(())
    })?;
    drop(db);
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    gateway::grant(&mut ws).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(
        start["session"]["extensions"],
        json!({"schema":1,"memory_tools":true,"memory_recall":true}),
        "{start}"
    );
    let query = |agent| {
        Message::Text(json!({"type":"event","event":{"event":"memory_relay_request","request_id":"r","session_id":"n-a","agent_no":agent,"request":{"path":"/v1/context","body":"{}"}}}).to_string().into())
    };
    ws.send(query(1)).await?;
    let cmd = gateway::control(&mut ws).await?.clone();
    assert_eq!(cmd["command"], "memory_relay", "{cmd}");
    assert_eq!(
        cmd["identity"],
        json!({"workspace":"demo","session":"n-a","provider":"codex","machine":"fixture"})
    );
    ws.send(Message::Text(json!({"type":"event","event":{"event":"memory_relay_response","request_id":cmd["request_id"],"response":{"status":503,"body":"{}"}}}).to_string().into())).await?;
    let answer = gateway::control(&mut ws).await?;
    assert_eq!(answer["request_id"], "r", "{answer}");
    assert_eq!(answer["response"]["status"], 503);
    ws.send(query(2)).await?;
    assert_eq!(gateway::control(&mut ws).await?["response"]["status"], 403);
    // The released worker omits the separate descriptor on its snapshot.
    let mut observed = start.clone();
    observed["session"]
        .as_object_mut()
        .unwrap()
        .remove("extensions");
    let prompt = workers::ready(&mut ws, &observed, "w").await?;
    assert!(prompt.to_string().contains("keep"));
    let page = api_reading(
        &host,
        &json!({"tag":"history","session":"n-a"}),
        "memory_notice",
    )
    .await?;
    assert!(
        page["summary"]["memory_notice"]
            .as_str()
            .unwrap_or("")
            .contains("Zion"),
        "{page}"
    );
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    for (rev, enabled, status) in [(0, false, 200), (1, true, 428)] {
        let change = json!({"session":"n-a","change":{"session":"n-a","provider":"codex","base":1,"revision":rev,"rules":{"memory_recall":enabled}}});
        let (code, text) = host
            .request("/v1/session-tools", Some(&change.to_string()), &headers)
            .await?;
        assert_eq!(code, status, "{text}");
        ws.send(query(1)).await?;
        assert_eq!(gateway::control(&mut ws).await?["response"]["status"], 403);
    }
    host.stop().await
}

#[path = "memory.rs"]
mod memory;

#[tokio::test]
#[ignore = "staged Pack"]
async fn completed_checkout_survives_lost_answer() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let first = read(&mut ws).await?["command"].clone();
    host.child.kill().await?;
    let host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let again = read(&mut ws).await?["command"].clone();
    assert_ne!(again["request_id"], first["request_id"]);
    let op = &first["payload"]["operation"];
    assert!(op.is_string());
    assert_eq!(again["payload"]["operation"], *op);
    let body = json!({"type":"event","event":{"event":"adapter_response","request_id":again["request_id"],"accepted":true,"payload":{"source_path":"/source","path":"/worktrees/n-a","created":false,"revision":"abc","isolated":true,"completed_operation":op,"checkout_proof":"tree"}}});
    ws.send(Message::Text(body.to_string().into())).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(start["session"]["cwd"], "/worktrees/n-a");
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn checkout_receipt_for_another_operation_is_not_a_launch() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    let body = json!({"type":"event","event":{"event":"adapter_response","request_id":id,"accepted":true,"payload":{"source_path":"/source","path":"/worktrees/n-a","created":false,"revision":"abc","isolated":true,"completed_operation":"worktree-00000000000000000000000000000000","checkout_proof":"foreign"}}});
    ws.send(Message::Text(body.to_string().into())).await?;
    ticket(&host).await?;
    ensure!(
        timeout(Duration::from_millis(250), read(&mut ws))
            .await
            .is_err()
    );
    host.stop().await
}
