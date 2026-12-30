use super::*;

const NAMES: [&str; 4] = ["read-only", "workspace-write", "agent", "agent-full-access"];

pub(super) fn config(root: &Path) -> Result<PathBuf> {
    let cfg = prepare(root)?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["access_modes"] = json!(true);
    data["steer"] = json!(true);
    fs::write(&cfg, data.to_string())?;
    Ok(cfg)
}
fn creation() -> Value {
    json!({"tag":"create","session":"n-a","provider":"codex","operation":"one","first":"first","mode":"read-only"})
}
fn set(operation: &str, value: &str) -> Value {
    json!({"tag":"set_option","session":"n-a","option":"mode","operation":operation,"value":value})
}
fn report(mode: &str, offered: &[&str]) -> Value {
    let list: Vec<_> = offered
        .iter()
        .map(|v| json!({"value":v,"name":v}))
        .collect();
    json!({"event":"config_options","options":[{"id":"mode","currentValue":mode,"options":list}]})
}
async fn history(host: &Process) -> Result<Value> {
    api(host, &json!({"tag":"history","session":"n-a"})).await
}
async fn until(host: &Process, check: impl Fn(&Value) -> bool) -> Result<Value> {
    for _ in 0..400 {
        let page = history(host).await?;
        if check(&page) {
            return Ok(page);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    anyhow::bail!("{}", history(host).await?)
}
/// Every frame up to the receipt of one event, without a prompt among them.
async fn no_prompt(ws: &mut Socket, seq: u64) -> Result<()> {
    loop {
        let msg = read(ws).await?;
        assert_ne!(msg["frame"]["command"]["command"], "prompt", "{msg}");
        if msg["frame"]["type"] == "ack" && msg["frame"]["runtime_seq"] == seq {
            return Ok(());
        }
    }
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn modes_off() -> Result<()> {
    let root = tempfile::tempdir()?;
    let host = Process::start(&prepare(root.path())?).await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (_, body) = host.request("/v1/projects", None, &headers).await?;
    assert!(!body.contains("access_modes"), "{body}");
    assert!(api(&host, &creation()).await.is_err());
    let mut plain = creation();
    plain.as_object_mut().unwrap().remove("mode");
    api(&host, &plain).await?;
    assert!(history(&host).await?["summary"].get("mode").is_none());
    assert!(api(&host, &set("two", "agent")).await.is_err());
    host.stop().await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn modes_hold_every_prompt_until_confirmed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut host = Process::start(&cfg).await?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (_, body) = host.request("/v1/projects", None, &headers).await?;
    let list: Value = serde_json::from_str(&body)?;
    let offered = list["accounts"][0]["access_modes"].as_array().unwrap();
    assert_eq!(
        offered.iter().map(|o| &o["value"]).collect::<Vec<_>>(),
        NAMES
    );
    assert_eq!(offered[3]["default"], true);

    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let mut c = creation();
    api(&host, &c).await?;
    api(&host, &c).await?;
    c["mode"] = json!("agent");
    assert!(api(&host, &c).await.is_err());
    c["session"] = json!("n-b");
    c["mode"] = json!("everything");
    assert!(api(&host, &c).await.is_err());

    let start = next(&mut ws, "ensure_session").await?;
    assert!(start["session"].get("initial_config_preferences").is_none());
    send(
        &mut ws,
        json!({"type":"snapshot","worker":snapshot(&start)}),
    )
    .await?;
    // The worker starts in the widest mode.
    event(&mut ws, 1, report(NAMES[3], &NAMES)).await?;
    event(&mut ws, 2, json!({"event":"status","state":"running"})).await?;
    let first = next(&mut ws, "set_config_option").await?;
    assert_eq!(
        (&first["config_id"], &first["value"]),
        (&json!("mode"), &json!("read-only"))
    );
    let page = until(&host, |p| p["summary"]["issue"]["input_id"] == "options").await?;
    assert!(
        page["summary"]["issue"]["reason"]
            .as_str()
            .unwrap()
            .contains("access mode")
    );
    assert_eq!(page["summary"]["mode"], "read-only");

    // Killed between the change and its report. The switch goes off as well:
    // the stored choice still holds the prompt.
    host.child.kill().await?;
    drop(ws);
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["access_modes"] = json!(false);
    fs::write(&cfg, data.to_string())?;
    let mut host = Process::start(&cfg).await?;
    let mut w = snapshot(&start);
    w["last_runtime_seq"] = json!(2);
    let mut ws = inventory(&host, &key, &enc, w.clone()).await?;
    event(&mut ws, 3, report(NAMES[3], &NAMES)).await?;
    no_prompt(&mut ws, 3).await?;
    data["access_modes"] = json!(true);
    fs::write(&cfg, data.to_string())?;
    host.child.kill().await?;
    drop(ws);
    let host = Process::start(&cfg).await?;
    w["last_runtime_seq"] = json!(3);
    let mut ws = inventory(&host, &key, &enc, w).await?;

    event(&mut ws, 4, report("read-only", &NAMES)).await?;
    let prompt = next(&mut ws, "prompt").await?;
    assert_eq!(prompt["content"][0]["text"], "first");
    let id = &prompt["command_id"];
    event(
        &mut ws,
        5,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
    .await?;
    until(&host, |p| p["summary"]["steer"]["prompt"] == "one").await?;

    // A change during the turn applies to the next one. The running turn
    // takes no more text, because that would still run in its mode.
    let edit = set("two", "workspace-write");
    api(&host, &edit).await?;
    api(&host, &edit).await?;
    api(
        &host,
        &json!({"tag":"lookup","session":"n-a","operation":"two"}),
    )
    .await?;
    assert!(api(&host, &set("two", "agent")).await.is_err());
    let page = history(&host).await?;
    assert_eq!(page["summary"]["mode"], "workspace-write");
    assert!(page["summary"]["steer"].is_null());
    let more =
        json!({"tag":"steer","session":"n-a","operation":"more","prompt":"one","text":"more"});
    assert!(api(&host, &more).await.is_err());
    api(
        &host,
        &json!({"tag":"prompt","session":"n-a","operation":"three","text":"second"}),
    )
    .await?;
    event(
        &mut ws,
        6,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    let change = next(&mut ws, "set_config_option").await?;
    assert_eq!(change["value"], "workspace-write");
    event(&mut ws, 7, report("read-only", &NAMES)).await?;
    no_prompt(&mut ws, 7).await?;
    // Another mode than the chosen one is no confirmation either.
    event(&mut ws, 8, report(NAMES[3], &NAMES)).await?;
    no_prompt(&mut ws, 8).await?;
    event(&mut ws, 9, report("workspace-write", &NAMES)).await?;
    assert_eq!(
        next(&mut ws, "prompt").await?["content"][0]["text"],
        "second"
    );

    // A mode the worker does not offer is refused, and one that it stopped
    // offering keeps the prompt with a reason.
    event(&mut ws, 10, report("workspace-write", &NAMES[..2])).await?;
    until(&host, |p| p["summary"]["last"] == 10).await?;
    assert!(api(&host, &set("four", "agent")).await.is_err());
    host.stop().await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn modes_apply_to_every_new_worker() -> Result<()> {
    let root = tempfile::tempdir()?;
    let host = Process::start(&config(root.path())?).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &creation()).await?;
    let start = next(&mut ws, "ensure_session").await?;
    send(
        &mut ws,
        json!({"type":"snapshot","worker":snapshot(&start)}),
    )
    .await?;
    event(&mut ws, 1, report(NAMES[3], &NAMES)).await?;
    event(&mut ws, 2, json!({"event":"status","state":"running"})).await?;
    next(&mut ws, "set_config_option").await?;
    event(&mut ws, 3, report("read-only", &NAMES)).await?;
    let id = next(&mut ws, "prompt").await?["command_id"].clone();
    for (n, body) in [
        (
            4,
            json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
        ),
        (
            5,
            json!({"event":"turn_started","turn_id":id,"command_id":id}),
        ),
        (
            6,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
        (7, json!({"event":"status","state":"exited","detail":null})),
    ] {
        event(&mut ws, n, body).await?;
    }
    until(&host, |p| {
        p["items"][0]["state"]["tag"] == "ended" && p["summary"]["worker"].is_null()
    })
    .await?;
    api(
        &host,
        &json!({"tag":"prompt","session":"n-a","operation":"two","text":"second"}),
    )
    .await?;
    let resume = json!({"tag":"resume","session":"n-a","operation":"res"});
    timeout(Duration::from_secs(4), async {
        while api(&host, &resume).await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    let fresh = next(&mut ws, "ensure_session").await?;
    let mut w = snapshot(&fresh);
    w["worker_epoch"] = json!("w2");
    send(&mut ws, json!({"type":"snapshot","worker":w})).await?;
    let mut again = async |seq: u64, body: Value| {
        send(&mut ws, json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w2","runtime_seq":seq,"event":body})).await
    };
    again(1, report(NAMES[3], &NAMES)).await?;
    again(2, json!({"event":"status","state":"running"})).await?;
    assert_eq!(
        next(&mut ws, "set_config_option").await?["value"],
        "read-only"
    );
    // This worker lost the mode from its list.
    send(&mut ws, json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w2","runtime_seq":3,"event":report(NAMES[3], &NAMES[1..])})).await?;
    no_prompt(&mut ws, 3).await?;
    until(&host, |p| {
        p["summary"]["issue"]["reason"]
            .as_str()
            .is_some_and(|r| r.contains("does not offer the chosen access mode"))
    })
    .await?;
    api(&host, &set("three", "workspace-write")).await?;
    assert_eq!(
        next(&mut ws, "set_config_option").await?["value"],
        "workspace-write"
    );
    send(&mut ws, json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w2","runtime_seq":4,"event":report("workspace-write", &NAMES[1..])})).await?;
    assert_eq!(
        next(&mut ws, "prompt").await?["content"][0]["text"],
        "second"
    );
    host.stop().await
}

/// Two changes are on their way when the worker answers the first one, and
/// then the person returns to that value. The old answer proves nothing.
async fn answer_of_an_earlier_change(option: &str, first: &str, second: &str) -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = config(root.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["session_options"] = json!(true);
    fs::write(&cfg, data.to_string())?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let create = json!({"tag":"create","session":"n-a","provider":"codex","operation":"one","first":"first",option:first});
    api(&host, &create).await?;
    let mut start = next(&mut ws, "ensure_session").await?;
    start["session"]
        .as_object_mut()
        .unwrap()
        .remove("initial_config_preferences");
    let set = |operation: &str, value: &str| json!({"tag":"set_option","session":"n-a","option":option,"operation":operation,"value":value});
    let id = if option == "effort" {
        "reasoning_effort"
    } else {
        option
    };
    let report = |value: &str| json!({"event":"config_options","options":[{"id":id,"currentValue":value,"options":[{"value":first},{"value":second},{"value":"third"}]}]});
    send(
        &mut ws,
        json!({"type":"snapshot","worker":snapshot(&start)}),
    )
    .await?;
    event(&mut ws, 1, report(second)).await?;
    event(&mut ws, 2, json!({"event":"status","state":"running"})).await?;
    let mut last = 2;
    for (operation, value) in [("", first), ("two", second), ("three", first)] {
        if !operation.is_empty() {
            api(&host, &set(operation, value)).await?;
        }
        assert_eq!(next(&mut ws, "set_config_option").await?["value"], value);
        if operation == "two" {
            last += 1;
            event(&mut ws, last, report(first)).await?;
            no_prompt(&mut ws, last).await?;
        }
    }
    // The worker reports a change more than once. This is still the first.
    event(&mut ws, 4, report(first)).await?;
    no_prompt(&mut ws, 4).await?;
    until(&host, |p| {
        p["summary"]["issue"]["reason"]
            .as_str()
            .is_some_and(|r| r.contains("an earlier change"))
    })
    .await?;
    // The order also outlives the service.
    host.child.kill().await?;
    drop(ws);
    let host = Process::start(&cfg).await?;
    let mut w = snapshot(&start);
    w["last_runtime_seq"] = json!(4);
    let mut ws = inventory(&host, &key, &enc, w).await?;
    event(&mut ws, 5, report(first)).await?;
    no_prompt(&mut ws, 5).await?;
    event(&mut ws, 6, report(second)).await?;
    no_prompt(&mut ws, 6).await?;
    event(&mut ws, 7, report(first)).await?;
    let prompt = next(&mut ws, "prompt").await?;
    assert_eq!(prompt["content"][0]["text"], "first");
    host.stop().await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn modes_answer_of_an_earlier_change() -> Result<()> {
    answer_of_an_earlier_change("mode", NAMES[0], NAMES[3]).await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn modes_answer_of_an_earlier_model() -> Result<()> {
    answer_of_an_earlier_change("model", "small", "large").await
}

#[tokio::test]
#[ignore = "staged session Pack"]
async fn modes_answer_of_an_earlier_effort() -> Result<()> {
    answer_of_an_earlier_change("effort", "low", "high").await
}

/// A change that is never answered does not close the session: its failure
/// is an answer, and so is one to a later value that nothing else reports.
#[tokio::test]
#[ignore = "staged session Pack"]
async fn modes_change_without_an_answer() -> Result<()> {
    for failed in [true, false] {
        let root = tempfile::tempdir()?;
        let host = Process::start(&config(root.path())?).await?;
        let (key, enc) = enroll(&host, root.path()).await?;
        let mut ws = online(&host, &key, &enc).await?;
        api(&host, &creation()).await?;
        let start = next(&mut ws, "ensure_session").await?;
        send(
            &mut ws,
            json!({"type":"snapshot","worker":snapshot(&start)}),
        )
        .await?;
        event(&mut ws, 1, report(NAMES[3], &NAMES)).await?;
        event(&mut ws, 2, json!({"event":"status","state":"running"})).await?;
        next(&mut ws, "set_config_option").await?;
        if failed {
            let error = json!({"event":"error","message":"set mode: refused"});
            event(&mut ws, 3, error).await?;
        } else {
            event(&mut ws, 3, report(NAMES[3], &NAMES)).await?;
        }
        no_prompt(&mut ws, 3).await?;
        api(&host, &set("two", NAMES[3])).await?;
        assert_eq!(next(&mut ws, "set_config_option").await?["value"], NAMES[3]);
        event(&mut ws, 4, report(NAMES[3], &NAMES)).await?;
        if !failed {
            no_prompt(&mut ws, 4).await?;
            api(&host, &set("three", NAMES[1])).await?;
            assert_eq!(next(&mut ws, "set_config_option").await?["value"], NAMES[1]);
            event(&mut ws, 5, report(NAMES[1], &NAMES)).await?;
        }
        next(&mut ws, "prompt").await?;
        host.stop().await?;
    }
    Ok(())
}

/// The first of three changes never reached the worker.
#[tokio::test]
#[ignore = "staged session Pack"]
async fn modes_lost_change_before_two_others() -> Result<()> {
    let root = tempfile::tempdir()?;
    let host = Process::start(&config(root.path())?).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &creation()).await?;
    let start = next(&mut ws, "ensure_session").await?;
    send(
        &mut ws,
        json!({"type":"snapshot","worker":snapshot(&start)}),
    )
    .await?;
    event(&mut ws, 1, report(NAMES[3], &NAMES)).await?;
    event(&mut ws, 2, json!({"event":"status","state":"running"})).await?;
    next(&mut ws, "set_config_option").await?;
    for (operation, value) in [("two", NAMES[1]), ("three", NAMES[0])] {
        api(&host, &set(operation, value)).await?;
        assert_eq!(next(&mut ws, "set_config_option").await?["value"], value);
    }
    event(&mut ws, 3, report(NAMES[1], &NAMES)).await?;
    no_prompt(&mut ws, 3).await?;
    event(&mut ws, 4, report(NAMES[0], &NAMES)).await?;
    next(&mut ws, "prompt").await?;
    host.stop().await
}
