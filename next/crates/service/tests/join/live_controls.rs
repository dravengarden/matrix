use super::*;

async fn start(root: &Path, feature: &str) -> Result<(Process, Socket, Value)> {
    let cfg = config(root)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    for flag in feature.split(',') {
        v[flag] = json!(true);
    }
    if feature == "message_pins" {
        v["documents"] = json!(true);
    }
    fs::write(&cfg, v.to_string())?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &create("n-a")).await?;
    let id = request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let mut start = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &start, "w").await?;
    assert_eq!(
        prompt["observe_subagents"] == true,
        v["worker_subagents"] == true
    );
    start["prompt_id"] = prompt["command_id"].clone();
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
                assert!(body.contains("\"status\":\"running\""));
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

#[tokio::test]
#[ignore = "staged Pack"]
async fn side_question_only_on_advertised_worker() -> Result<()> {
    question(false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn side_question_disconnect_is_unknown_after_restart() -> Result<()> {
    question(true).await
}

async fn question(disconnect: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, start) = start(root.path(), "side_questions").await?;
    let config_path = root.path().join("config");
    let q = json!({"session":"n-a","operation":"side1","worker":"w","question":"why?"});
    let query = json!({"session":"n-a"});
    assert_eq!(post(&host, "/v1/side", q.clone()).await?.0, 409);
    event(
        &mut ws,
        2,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
    )
    .await?;
    let mut w = snapshot(&start);
    w["agent_session_id"] = json!("thread");
    w["last_runtime_seq"] = json!(2);
    w["generation"] = start["session"]["generation"].clone();
    w["btw"] = json!({"supported":true,"streaming":true,"multi_turn":true,"cancel":true,"promote_native":false});
    send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
    timeout(Duration::from_secs(3), async {
        while !post(&host, "/v1/side/read", query.clone())
            .await
            .unwrap()
            .1
            .contains("\"worker\"")
        {
            tokio::time::sleep(Duration::from_millis(20)).await
        }
    })
    .await?;
    let reply = post(&host, "/v1/side", q.clone()).await?;
    assert_eq!(reply.0, 202, "{reply:?}");
    let status = post(&host, "/v1/side/read", query.clone()).await?;
    assert!(status.1.contains("pending"), "{status:?}");
    let cmd = workers::next(&mut ws, "btw_ask").await?;
    assert_eq!(cmd["question"], "why?");
    assert_ne!(post(&host, "/v1/side", q).await?.0, 202);
    if disconnect {
        drop(ws);
        host.stop().await?;
        let reopened = Process::start(&config_path).await?;
        let status = post(&reopened, "/v1/side/read", query).await?;
        assert!(status.1.contains("unclear"), "{status:?}");
        return reopened.stop().await;
    }
    send(&mut ws,json!({"type":"btw_event","worker_epoch":"w","session_id":"n-a","request_id":cmd["request_id"],"conversation_id":cmd["conversation_id"],"event":{"kind":"completed","answer":"because","synthetic":false}})).await?;
    workers::next(&mut ws, "btw_discard").await?;
    let status = post(&host, "/v1/side/read", query).await?;
    assert!(status.1.contains("because"), "{status:?}");
    let another = json!({"session":"n-a","operation":"side2","worker":"w","question":"again?"});
    assert_eq!(post(&host, "/v1/side", another).await?.0, 409);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn pin_completed_reply_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, start) = start(root.path(), "message_pins").await?;
    let id = &start["prompt_id"];
    event(
        &mut ws,
        2,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    for (seq, text) in [(3, "one"), (4, " two")] {
        event(&mut ws,seq,json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}})).await?;
    }
    let req = json!({"session":"n-a","first":3,"last":4});
    assert_eq!(post(&host, "/v1/pins", req.clone()).await?.0, 409);
    event(
        &mut ws,
        5,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    let detail = timeout(Duration::from_secs(5), async {
        loop {
            let (code, s) = post(&host, "/v1/pins", req.clone()).await.unwrap();
            if code == 200 {
                break s;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    assert!(detail.contains("one two"));
    assert_eq!(post(&host, "/v1/pins", req).await?.1, detail);
    let key = json!({"id":serde_json::from_str::<Value>(&detail)?["doc"]["id"]});
    assert_eq!(post(&host, "/v1/pins/read", key.clone()).await?.1, detail);
    let (_, list) = post(&host, "/v1/documents", json!({"trashed":false})).await?;
    assert_eq!(
        serde_json::from_str::<Value>(&list)?["docs"][0]["id"],
        key["id"]
    );
    assert_eq!(post(&host, "/v1/pins/remove", key.clone()).await?.0, 200);
    assert_eq!(post(&host, "/v1/pins/read", key).await?.0, 409);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn observed_subagent_leaves_activity_when_finished() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, _) = start(root.path(), "worker_subagents,activity").await?;
    for (seq, state) in [(2, "running"), (3, "completed")] {
        event(&mut ws,seq,json!({"event":"update","update":{"sessionUpdate":"cowboy_subagent","sessionId":"child","title":"Check files","state":state}})).await?;
        timeout(Duration::from_secs(5), async {
            loop {
                let (_, body) = post(&host, "/v1/activity", json!({"session":"n-a"}))
                    .await
                    .unwrap();
                if let Ok(v) = serde_json::from_str::<Value>(&body)
                    && v["position"] == seq
                {
                    let (code, answer) = post(
                        &host,
                        "/v1/children/lookup",
                        json!({"session":"n-a","ids":["child"]}),
                    )
                    .await
                    .unwrap();
                    assert_eq!(code, 200);
                    if !answer.contains(state)
                        || body.contains("Check files") != (state == "running")
                    {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        continue;
                    }
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await?;
    }
    event(&mut ws, 4, json!({"event":"update","update":{"sessionUpdate":"cowboy_subagent_event","childSessionId":"child","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"child only"}}}})).await?;
    timeout(Duration::from_secs(5), async {
        loop {
            let (code, page) = post(
                &host,
                "/v1/children/read",
                json!({"session":"n-a","child":"child"}),
            )
            .await
            .unwrap();
            assert_eq!(code, 200);
            if page.contains("child only") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await?;
    let (code, _) = post(
        &host,
        "/v1/children/read",
        json!({"session":"n-foreign","child":"child"}),
    )
    .await?;
    assert_eq!(code, 409);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn observing_children_alone_never_authorizes_terminal_control() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, _) = start(root.path(), "worker_subagents").await?;
    event(&mut ws,2,json!({"event":"update","update":{"sessionUpdate":"cowboy_worker_task_report","report":{"owner":"owner","source":"native_acp","fresh":true,"tasks":[{"task_id":"t","entity_type":"terminal","status":"running","title":"Compile","assignment_generation":42,"can_cancel_terminal":true}]}}})).await?;
    event(&mut ws,3,json!({"event":"update","update":{"sessionUpdate":"cowboy_subagent","sessionId":"child","title":"Read","state":"running"}})).await?;
    timeout(Duration::from_secs(5), async {
        loop {
            let (code, page) = post(
                &host,
                "/v1/children/lookup",
                json!({"session":"n-a","ids":["child"]}),
            )
            .await
            .unwrap();
            assert_eq!(code, 200);
            if page.contains("Read") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await?;
    assert_eq!(
        post(&host, "/v1/activity", json!({"session":"n-a"}))
            .await?
            .0,
        404
    );
    let req = json!({"session":"n-a","operation":"stop-1","worker":"w","position":2,"slot":0});
    assert_eq!(post(&host, "/v1/activity/stop", req).await?.0, 409);
    assert!(
        timeout(
            Duration::from_millis(300),
            workers::next(&mut ws, "cancel_acp_terminal")
        )
        .await
        .is_err()
    );
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn linked_creation_uses_one_frozen_reply() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut ws, start) = start(root.path(), "create_context").await?;
    let id = &start["prompt_id"];
    event(
        &mut ws,
        2,
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
    )
    .await?;
    let chunk = |text: &str| json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}});
    event(&mut ws, 3, chunk("selected excerpt")).await?;
    timeout(Duration::from_secs(5), async {
        while api(&host, &json!({"tag":"history","session":"n-a"}))
            .await
            .unwrap()["summary"]["last"]
            .as_u64()
            .unwrap_or(0)
            < 3
        {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await?;
    let mut linked = create("n-b");
    linked["sources"] = json!(["n-missing"]);
    assert!(api(&host, &linked).await.is_err());
    linked["sources"] = json!(["n-a", "n-a"]);
    assert!(api(&host, &linked).await.is_err());
    linked["sources"] = json!(["n-a"]);
    api(&host, &linked).await?;
    api(&host, &linked).await?;
    assert!(api(&host, &create("n-b")).await.is_err());
    let q = json!({"session":"n-b"});
    let read = || post(&host, "/v1/linked", q.clone());
    assert_eq!(
        serde_json::from_str::<Value>(&read().await?.1)?["claimed"],
        false
    );
    event(&mut ws, 4, chunk("later answer")).await?;
    event(
        &mut ws,
        5,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    let req = loop {
        let frame = super::read(&mut ws).await?;
        if frame["command"]["command"] == "adapter_request" {
            assert_eq!(frame["command"]["payload"]["session_id"], "n-b");
            break frame["command"]["request_id"].clone();
        }
        assert_eq!(frame["frame"]["type"], "ack", "{frame}");
    };
    reply(&mut ws, req, "/worktrees/n-b", true).await?;
    let b = workers::next(&mut ws, "ensure_session").await?;
    let prompt = workers::ready(&mut ws, &b, "second").await?;
    let text = prompt["content"][0]["text"].as_str().context("no text")?;
    assert!(
        text.contains("selected excerpt")
            && !text.contains("later answer")
            && text.ends_with("keep"),
        "{text}"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&read().await?.1)?["claimed"],
        true
    );
    host.stop().await
}
