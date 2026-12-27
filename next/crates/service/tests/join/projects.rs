use super::*;
fn config(root: &Path) -> Result<PathBuf> {
    let path = prepare(root)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["projects"] = json!([{"name":"demo","machine":"fixture","source_path":"/source"}]);
    fs::write(&path, cfg.to_string())?;
    Config::read(&path)?;
    Ok(path)
}
fn create(s: &str) -> Value {
    json!({"tag":"create","provider":"codex","session":s,"operation":"one","project":"demo","first":"keep"})
}
async fn request(ws: &mut Socket, s: &str) -> Result<Value> {
    let frame = read(ws).await?;
    let cmd = &frame["command"];
    assert_eq!(cmd["command"], "adapter_request", "{frame}");
    assert_eq!(cmd["adapter"], "workspace");
    assert_eq!(
        cmd["payload"],
        json!({"root":"/source","session_id":s,"base_session_id":null})
    );
    Ok(cmd["request_id"].clone())
}
async fn reply(ws: &mut Socket, id: Value, path: &str, isolated: bool) -> Result<()> {
    let body = json!({"type":"event","event":{"event":"adapter_response","request_id":id,"accepted":true,"payload":{"source_path":"/source","path":path,"created":false,"revision":"abc","upstream_ref":null,"isolated":isolated}}});
    ws.send(Message::Text(body.to_string().into())).await?;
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
        json!({"projects":[{"name":"demo","machine":"fixture"}],"accounts":[{"scope":"fixture","provider":"codex","machine":"fixture"}]})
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
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"end_turn"}),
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
