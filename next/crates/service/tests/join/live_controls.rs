use super::*;

async fn start(root: &Path, feature: &str) -> Result<(Process, Socket, Value)> {
    let cfg = config(root)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    v[feature] = json!(true);
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    workers::ready(&mut ws, &start, "w").await?;
    Ok((host, ws, start))
}
async fn post(host: &Process, path: &str, q: Value) -> Result<(u16, String)> {
    host.request(
        path,
        Some(&q.to_string()),
        &format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n"),
    )
    .await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn reported_task_stop_is_bound_to_one_assignment() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, _) = start(root.path(), "activity").await?;
    let report = |tasks: Value| json!({"event":"update","update":{"sessionUpdate":"cowboy_worker_task_report","report":{"owner":"owner","source":"native_acp","fresh":true,"tasks":tasks}}});
    event(&mut ws,2,report(json!([{"task_id":"t","entity_type":"terminal","status":"running","title":"Compile","assignment_generation":42,"can_cancel_terminal":true}]))).await?;
    let list = json!({"session":"n-a"});
    let req = json!({"session":"n-a","operation":"stop-1","worker":"w","position":2,"slot":0});
    let path = "/v1/activity/stop";
    let read = "/v1/activity";
    timeout(Duration::from_secs(3), async {
        loop {
            let (_, body) = post(&host, read, list.clone()).await.unwrap();
            if body.contains("Compile") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    assert_eq!(post(&host, path, req.clone()).await?.0, 202);
    let cmd = workers::next(&mut ws, "cancel_acp_terminal").await?;
    assert_eq!(
        cmd["target"],
        json!({"owner":"owner","terminal_id":"t","worker_epoch":"w","assignment_generation":42})
    );
    assert_eq!(post(&host, path, req.clone()).await?.0, 409);
    event(&mut ws, 3, report(json!([]))).await?;
    timeout(Duration::from_secs(3), async {
        while !post(&host, read, list.clone())
            .await
            .unwrap()
            .1
            .contains("\"rows\":[]")
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    let mut stale = req;
    stale["operation"] = json!("stop-2");
    assert_eq!(post(&host, path, stale).await?.0, 409);
    host.stop().await
}
