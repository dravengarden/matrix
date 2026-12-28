use super::*;

pub(super) fn config(root: &Path) -> Result<PathBuf> {
    let cfg = prepare(root)?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["session_options"] = json!(true);
    fs::write(&cfg, data.to_string())?;
    Ok(cfg)
}

fn creation() -> Value {
    json!({"tag":"create","session":"n-a","provider":"codex","operation":"one","first":"first","model":"small","effort":"low"})
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn r7_off() -> Result<()> {
    let root = tempfile::tempdir()?;
    let host = Process::start(&prepare(root.path())?).await?;
    assert!(api(&host, &creation()).await.is_err());
    host.stop().await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn r7_options() -> Result<()> {
    options_and_turn(false).await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn r7_options_and_steer() -> Result<()> {
    options_and_turn(true).await
}

async fn options_and_turn(steer: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    if steer {
        let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
        data["steer"] = json!(true);
        fs::write(&cfg, data.to_string())?;
    }
    let host = Process::start(&cfg).await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (_, body) = host.request("/v1/projects", None, &headers).await?;
    assert_eq!(
        serde_json::from_str::<Value>(&body)?["session_options"],
        true
    );
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let mut c = creation();
    api(&host, &c).await?;
    let mut start = next(&mut ws, "ensure_session").await?;
    assert_eq!(
        start["session"]["initial_config_preferences"],
        json!({"model":"small","reasoning_effort":"low"})
    );
    c["model"] = json!("different");
    assert!(api(&host, &c).await.is_err());
    let mut edit = json!({"tag":"set_option","session":"n-a","option":"model","operation":"two","value":"large"});
    assert_eq!(api(&host, &edit).await?["tag"], "stored");
    api(&host, &edit).await?;
    api(
        &host,
        &json!({"tag":"lookup","session":"n-a","operation":"two"}),
    )
    .await?;
    let mut invalid = edit.clone();
    invalid["value"] = json!(123);
    invalid["operation"] = json!("bad");
    assert!(api(&host, &invalid).await.is_err());
    edit["value"] = json!("small");
    assert!(api(&host, &edit).await.is_err());
    edit["operation"] = json!("invalid");
    edit["option"] = json!("permission_mode");
    assert!(api(&host, &edit).await.is_err());
    start["session"]
        .as_object_mut()
        .unwrap()
        .remove("initial_config_preferences");
    let mut w = snapshot(&start);
    w["supports_current_turn"] = json!(true);
    w["last_runtime_seq"] = json!(2);
    send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
    let options = |m: &str| json!({"event":"config_options","options":[{"id":"model","currentValue":m},{"id":"reasoning_effort","currentValue":"low"}]});
    event(&mut ws, 1, options("small")).await?;
    event(&mut ws, 2, json!({"event":"status","state":"running"})).await?;
    let set = next(&mut ws, "set_config_option").await?;
    assert_eq!(set["config_id"], "model");
    assert_eq!(set["value"], "large");
    api(&host,&json!({"tag":"set_option","session":"n-a","option":"model","operation":"two","value":"large"})).await?;
    let history = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
    assert_eq!(history["summary"]["issue"]["input_id"], "options");
    let reported = &history["summary"]["options"][0];
    assert_eq!(reported["currentValue"], "small");
    assert_eq!(reported["nextValue"], "large");
    // The previous command can still take effect. Reverting the selection
    // must not use the report from before that command as proof.
    api(&host,&json!({"tag":"set_option","session":"n-a","option":"model","operation":"three","value":"small"})).await?;
    let revert = next(&mut ws, "set_config_option").await?;
    assert_ne!(set["command_id"], revert["command_id"]);
    assert_eq!(revert["value"], "small");
    event(&mut ws, 3, options("large")).await?;
    // A fresh report of the wrong value cannot release the prompt or resend the change.
    loop {
        let msg = read(&mut ws).await?;
        assert_ne!(msg["frame"]["type"], "core_command");
        if msg["frame"]["runtime_seq"] == 3 {
            break;
        }
    }
    event(&mut ws, 4, options("small")).await?;
    let first = next(&mut ws, "prompt").await?;
    assert_eq!(first["content"][0]["text"], "first");
    let id = &first["command_id"];
    event(
        &mut ws,
        5,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
    .await?;
    let page = timeout(Duration::from_secs(4), async {
        loop {
            let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
            if page["summary"]["last"] == 5 {
                assert_eq!(page["summary"]["activity"], "busy");
                return Ok::<_, anyhow::Error>(page);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;
    let more = json!({"tag":"steer","session":"n-a","operation":"follow","prompt":"one","text":"additional"});
    if steer {
        assert_eq!(page["summary"]["steer"]["prompt"], "one", "{page}");
        assert_eq!(api(&host, &more).await?["tag"], "accepted");
        let write = next(&mut ws, "steer").await?;
        assert_eq!(write["turn_id"], *id);
        assert_eq!(write["worker_epoch"], "w");
        assert_eq!(write["content"][0]["text"], "additional");
    } else {
        assert!(page["summary"]["steer"].is_null());
        assert!(api(&host, &more).await.is_err());
    }
    host.stop().await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn locked_agent_options_refuse_session_edits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let host = Process::start(&cfg).await?;
    api(&host, &creation()).await?;
    host.stop().await?;
    Journal::open(&root.path().join("ledger"),&root.path().join("witness"))?.write_with(|tx|{
        let snapshot=json!({"id":"agent","revision":1,"slug":"agent","archived":false,"name":"Agent","runtime":"codex","backend":"codex","account_id":"fixture","model":"small","effort":"low","allow_session_override":false});
        tx.execute("INSERT INTO service_agent_bindings VALUES(?,?)",("n-a",serde_json::to_vec(&snapshot)?))?;
        Ok(())
    })?;
    let host = Process::start(&cfg).await?;
    for (option, value) in [("model", "large"), ("effort", "high")] {
        let ask = json!({"tag":"set_option","session":"n-a","option":option,"operation":option,"value":value});
        let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
        let (code, reply) = host
            .request(service::PATH, Some(&ask.to_string()), &headers)
            .await?;
        ensure!(
            code == 409 && reply.contains("agent options are fixed"),
            "{code} {reply}"
        );
    }
    host.stop().await
}
