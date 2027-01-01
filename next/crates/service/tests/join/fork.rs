use super::*;
use idle_recovery::*;
use projects::reply;
use trash::{older, refused, soon};

fn fork(session: &str, message: Option<&str>) -> Value {
    let mut q = json!({"tag":"fork","operation":format!("copy-{session}"),"session":session,"source":"n-a"});
    if let Some(message) = message {
        q["message"] = json!(message);
    }
    q
}
fn setup(root: &Path) -> Result<PathBuf> {
    let path = projects::config(root)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["repository_view"] = json!(["fixture"]);
    cfg["account"]["policy"]["limits"]["sessions_at_once"] = json!(4);
    cfg["account"]["policy"]["first_start_ms"] = json!(1);
    for offer in [
        "review_explain",
        "fork",
        "fork_target",
        "session_replace",
        "session_options",
        "create_context",
        "folders",
        "trash",
        "access_modes",
        "clear_conversation",
    ] {
        cfg[offer] = json!(true);
    }
    fs::write(&path, cfg.to_string())?;
    Ok(path)
}
async fn answer(ws: &mut Socket, seq: &mut u64, id: &Value, message: &str) -> Result<()> {
    for body in [
        json!({"event":"turn_started","command_id":id,"turn_id":id}),
        json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","messageId":message,"content":{"type":"text","text":message}}}),
    ] {
        *seq += 1;
        event(ws, *seq, body).await?;
    }
    Ok(())
}
async fn ends(ws: &mut Socket, seq: &mut u64, id: &Value) -> Result<()> {
    *seq += 1;
    event(
        ws,
        *seq,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await
}
async fn until(host: &Process, s: &str, check: impl Fn(&Value) -> bool) -> Result<Value> {
    timeout(Duration::from_secs(5), async {
        loop {
            let page = api_reading(host, &json!({"tag":"history","session":s}), "forked").await?;
            if check(&page["summary"]) {
                return Ok(page["summary"].clone());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .with_context(|| s.to_owned())?
}
fn mode(name: &str) -> Value {
    json!({"event":"config_options","options":[{"id":"mode","currentValue":name,"options":[{"value":"read-only","name":"r"},{"value":"agent","name":"a"}]}]})
}
/// Of the worktree that the new one begins with.
async fn tree(ws: &mut Socket, s: &str, base: &str) -> Result<Value> {
    let frame = loop {
        let frame = read(ws).await?;
        if frame["command"]["command"] == "adapter_request" {
            break frame;
        }
        ensure!(frame["frame"]["type"] != "core_command", "{frame}");
    };
    let mut payload = frame["command"]["payload"].clone();
    let operation = payload
        .as_object_mut()
        .and_then(|payload| payload.remove("operation"));
    ensure!(
        operation
            .as_ref()
            .and_then(Value::as_str)
            .is_some_and(|id| id.starts_with("worktree-")),
        "{frame}"
    );
    assert_eq!(
        payload,
        json!({"root":"/source","session_id":s,"base_session_id":base}),
        "{frame}"
    );
    Ok(frame["command"]["request_id"].clone())
}

/// A copy keeps the chosen turn, mode and folder, and starts no turn, also
/// with a kill before one of its steps.
async fn copied(kill: usize) -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = setup(root.path())?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let mut create = projects::create("n-a");
    create["mode"] = json!("read-only");
    api(&host, &create).await?;
    let id = projects::request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    assert!(start["session"].get("native_fork").is_none(), "{start}");
    let early = fork("n-early", None);
    refused(&host, &early, "wait for the first answer").await?;
    let mut seq = 3;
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
    let one = workers::next(&mut ws, "prompt").await?["command_id"].clone();
    answer(&mut ws, &mut seq, &one, "m-one").await?;
    ends(&mut ws, &mut seq, &one).await?;
    let first_end = seq;
    soon(&host, &more("second")).await?;
    let two = workers::next(&mut ws, "prompt").await?["command_id"].clone();
    answer(&mut ws, &mut seq, &two, "m-two").await?;
    until(&host, "n-a", |s| s["last"] == seq).await?;

    let person = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    for change in [
        json!({"tag":"create","id":"f1","name":"Work"}),
        json!({"tag":"file","sessions":["n-a"],"folder":"f1"}),
    ] {
        let body = json!({"operation":change["tag"],"change":change}).to_string();
        let (status, body) = host.request("/v1/folders", Some(&body), &person).await?;
        assert_eq!(status, 200, "{body}");
    }
    let token = admin(&cfg, "issue", "session", "n-a").await?;
    let (status, body) = host
        .request(
            service::PATH,
            Some(&fork("n-agent", Some("m-one")).to_string()),
            &format!("Authorization: Bearer {token}\r\n"),
        )
        .await?;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("person required"), "{body}");
    refused(&host, &early, "still working").await?;
    refused(&host, &fork("n-c", Some("m-two")), "did not end").await?;
    refused(&host, &fork("n-c", Some("m-none")), "did not end").await?;

    // From the first answer while the second turn still runs.
    let mut q = fork("n-b", Some("m-one"));
    if kill == 0 {
        q["target"] =
            json!({"provider":"codex","account":"fixture","model":"large","effort":"low"});
        let mut wrong = q.clone();
        wrong["target"]["project"] = json!("other");
        refused(&host, &wrong, "same agent").await?;
    }
    let receipt = api(&host, &q).await?;
    assert_eq!(receipt["session"], "n-b");
    let mut other = q.clone();
    other["message"] = json!("m-two");
    refused(&host, &other, "conflict").await?;
    refused(&host, &early, "still working").await?;
    let id = tree(&mut ws, "n-b", "n-a").await?;
    let alive = |seq| {
        let mut w = snapshot(&start);
        w["last_runtime_seq"] = json!(seq);
        w["agent_session_id"] = json!("thread");
        w
    };
    if kill == 1 {
        // The Machine did not answer yet, so it is asked again.
        host.child.kill().await?;
        host = Process::start(&cfg).await?;
        ws = line(&host, &key, &enc, vec![alive(seq)]).await?;
        let id = tree(&mut ws, "n-b", "n-a").await?;
        reply(&mut ws, id, "/worktrees/n-b", true).await?;
    } else {
        reply(&mut ws, id, "/worktrees/n-b", true).await?;
    }
    let copy = workers::next(&mut ws, "ensure_session").await?;
    let path = "/v1/repository/explain";
    let ask = r#"{"session":"n-a","reuse":"n-b"}"#;
    let (status, body) = host.request(path, Some(ask), &person).await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body)?,
        json!({"message":"m-one","reuse":"n-b"})
    );
    let (status, _) = host
        .request(
            path,
            Some(ask),
            &format!("Authorization: Bearer {token}\r\n"),
        )
        .await?;
    assert_eq!(status, 409);
    assert_eq!(copy["session"]["session_id"], "n-b");
    assert_eq!(copy["session"]["cwd"], "/worktrees/n-b");
    assert_eq!(
        copy["session"]["native_fork"],
        json!({"agent_session_id":"thread","message_id":"m-one"}),
        "{copy}"
    );
    assert!(copy["session"]["agent_session_id"].is_null(), "{copy}");
    let text = older(root.path())?;
    assert!(
        text.contains("first worker of a fork start and end before rollback for n-b"),
        "{text}"
    );
    let mut born = snapshot(&copy);
    if kill == 0 {
        assert_eq!(
            copy["session"]["initial_config_preferences"]["model"],
            "large"
        );
        born["launch"]
            .as_object_mut()
            .unwrap()
            .remove("initial_config_preferences");
    }
    born["launch"]
        .as_object_mut()
        .context("launch")?
        .remove("native_fork");
    born["last_runtime_seq"] = json!(0);
    if kill == 2 {
        // It started, but its first words were not heard.
        host.child.kill().await?;
        host = Process::start(&cfg).await?;
        ws = line(&host, &key, &enc, vec![alive(seq), born.clone()]).await?;
    } else {
        send(&mut ws, json!({"type":"snapshot","worker":born})).await?;
    }
    let tell = |seq: u64, body: Value| json!({"type":"worker_event","session_id":"n-b","worker_epoch":"w","runtime_seq":seq,"event":body});
    for (n, body) in [
        (
            1,
            json!({"event":"agent_session_id","agent_session_id":"copy","materialized":true}),
        ),
        // Its worker offers a wider mode than the source has.
        (
            2,
            if kill == 0 {
                let mut m = mode("agent");
                m["options"].as_array_mut().unwrap().extend([
                    json!({"id":"model","currentValue":"large"}),
                    json!({"id":"reasoning_effort","currentValue":"low"}),
                ]);
                m
            } else {
                mode("agent")
            },
        ),
        (3, json!({"event":"status","state":"running"})),
    ] {
        send(&mut ws, tell(n, body)).await?;
    }
    let row = until(&host, "n-b", |s| s["last"] == 3).await?;
    assert_eq!(
        row["forked"],
        json!({"session":"n-a","before":first_end + 1})
    );
    assert_eq!(row["title"], "keep (fork)");
    assert_eq!(
        (&row["mode"], &row["queued"]),
        (&json!("read-only"), &json!(0))
    );
    assert_eq!(row["project"], "demo");
    let (_, body) = host.request("/v1/folders", None, &person).await?;
    let places: Value = serde_json::from_str(&body)?;
    assert_eq!(
        places["places"],
        json!([{"session":"n-a","folder":"f1"},{"session":"n-b","folder":"f1"}])
    );
    if kill == 3 {
        host.child.kill().await?;
        host = Process::start(&cfg).await?;
        born["last_runtime_seq"] = json!(3);
        born["agent_session_id"] = json!("copy");
        ws = line(&host, &key, &enc, vec![alive(seq), born.clone()]).await?;
    }
    assert_eq!(api(&host, &q).await?["session"], "n-b");
    // Nothing is sent to the copy by itself, only the narrower mode.
    api(
        &host,
        &json!({"tag":"prompt","session":"n-b","operation":"own","text":"own"}),
    )
    .await?;
    let change = workers::next(&mut ws, "set_config_option").await?;
    assert_eq!(
        (&change["session_id"], &change["value"]),
        (&json!("n-b"), &json!("read-only"))
    );
    send(
        &mut ws,
        tell(
            4,
            if kill == 0 {
                let mut m = mode("read-only");
                m["options"].as_array_mut().unwrap().extend([
                    json!({"id":"model","currentValue":"large"}),
                    json!({"id":"reasoning_effort","currentValue":"low"}),
                ]);
                m
            } else {
                mode("read-only")
            },
        ),
    )
    .await?;
    let prompt = workers::next(&mut ws, "prompt").await?;
    assert_eq!(prompt["session_id"], "n-b");
    assert_eq!(prompt["content"][0]["text"], "own");
    let id = &prompt["command_id"];
    for (n, body) in [
        (
            5,
            json!({"event":"turn_started","command_id":id,"turn_id":id}),
        ),
        (
            6,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
        (7, json!({"event":"status","state":"exited"})),
    ] {
        if kill == 4 && n == 7 {
            soon(
                &host,
                &json!({"tag":"clear_conversation","session":"n-b","operation":"clear-copy"}),
            )
            .await?;
            workers::next(&mut ws, "hibernate_session").await?;
            let mut gone = slept(&copy, 6);
            gone["agent_session_id"] = json!("copy");
            gone["launch"]
                .as_object_mut()
                .context("launch")?
                .remove("native_fork");
            send(&mut ws, json!({"type":"snapshot","worker":gone})).await?;
            soon(
                &host,
                &json!({"tag":"prompt","session":"n-b","operation":"after","text":"after"}),
            )
            .await?;
            let fresh = workers::next(&mut ws, "ensure_session").await?;
            assert!(fresh["session"]["native_fork"].is_null(), "{fresh}");
            assert!(fresh["session"]["agent_session_id"].is_null());
            until(&host, "n-b", |s| s.get("forked").is_none()).await?;
            assert_eq!(api(&host, &q).await?["session"], "n-b");
            return host.stop().await;
        }
        send(&mut ws, tell(n, body)).await?;
    }
    // From here on it is a session like any other, also for an older reader.
    timeout(Duration::from_secs(5), async {
        while older(root.path())?.contains("first worker of a fork") {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;

    // The answer to a command is no point to begin at.
    ends(&mut ws, &mut seq, &two).await?;
    let mut status = more("status");
    status["text"] = json!("/status");
    soon(&host, &status).await?;
    let own = workers::next(&mut ws, "prompt").await?["command_id"].clone();
    answer(&mut ws, &mut seq, &own, "m-own").await?;
    ends(&mut ws, &mut seq, &own).await?;
    until(&host, "n-a", |s| s["last"] == seq).await?;
    let bad = fork("n-own", Some("m-own"));
    refused(&host, &bad, "the answer to a command").await?;

    // The whole source as soon as its turn is over.
    soon(&host, &fork("n-whole", None)).await?;
    let id = tree(&mut ws, "n-whole", "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-whole", true).await?;
    let copy = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(
        copy["session"]["native_fork"],
        json!({"agent_session_id":"thread"})
    );
    let text = older(root.path())?;
    assert!(text.contains("before rollback for n-whole"), "{text}");

    // The source goes on before its copy is made, which then ends where it was asked for.
    soon(&host, &fork("n-late", None)).await?;
    let id = tree(&mut ws, "n-late", "n-a").await?;
    soon(&host, &more("third")).await?;
    let three = workers::next(&mut ws, "prompt").await?["command_id"].clone();
    answer(&mut ws, &mut seq, &three, "m-three").await?;
    until(&host, "n-a", |s| s["last"] == seq).await?;
    reply(&mut ws, id, "/worktrees/n-late", true).await?;
    let copy = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(
        copy["session"]["native_fork"],
        json!({"agent_session_id":"thread","message_id":"m-own"})
    );
    if kill == 0 {
        let mut duplicate = fork("n-linked", None);
        duplicate["target"] = json!({"linked":true,"provider":"codex","account":"fixture","project":"demo","inherit":false});
        duplicate["target"]["before"] = json!(first_end + 1);
        refused(&host, &duplicate, "finished answer").await?;
        duplicate["target"]["before"] = json!(first_end);
        let ok = api(&host, &duplicate).await?;
        let (_, links) = host
            .request(
                "/v1/linked",
                Some(&json!({"session":"n-linked"}).to_string()),
                &person,
            )
            .await?;
        assert_eq!(
            serde_json::from_str::<Value>(&links)?["sources"][0]["before"],
            first_end - 1
        );
        assert_eq!(ok["session"], "n-linked");
        assert_eq!(api(&host, &duplicate).await?["session"], "n-linked");
        duplicate["target"]["inherit"] = json!(true);
        refused(&host, &duplicate, "conflict").await?;
    }
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn fork_survives_a_kill_at_each_step() -> Result<()> {
    for kill in 0..4 {
        copied(kill).await.context(format!("kill {kill}"))?;
    }
    Ok(())
}

/// Off by default, and only for sessions with a worktree of their own.
#[tokio::test]
#[ignore = "staged Pack"]
async fn fork_is_off_and_needs_a_worktree() -> Result<()> {
    let mut l = lab_with(600_000, false, true).await?;
    finish(&mut l).await?;
    refused(&l.host, &fork("n-b", None), "not available").await?;
    l.host.child.kill().await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&l.cfg)?)?;
    cfg["fork"] = json!(true);
    fs::write(&l.cfg, cfg.to_string())?;
    l.host = Process::start(&l.cfg).await?;
    refused(&l.host, &fork("n-b", None), "its own worktree").await?;
    assert!(history(&l.host, "n-b").await.is_err());
    l.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn clearing_a_fork_does_not_copy_its_source_again() -> Result<()> {
    copied(4).await
}

async fn handoff_call(host: &Process, q: Value) -> Result<(u16, String)> {
    host.request(
        "/v1/handoff",
        Some(&q.to_string()),
        &format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n"),
    )
    .await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn agent_change_commits_the_first_prompt_and_destination_together() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = setup(root.path())?;
    let mut host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    api(&host, &projects::create("n-a")).await?;
    let id = projects::request(&mut ws, "n-a").await?;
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
    let turn = &prompt["command_id"];
    let stage = json!({"action":"stage","session":"n-a","revision":0,"sources":["n-a"],"target":{"provider":"codex","account":"fixture","linked":true,"project":"demo"},"machine":"fixture"});
    assert_eq!(handoff_call(&host, stage.clone()).await?.0, 409);
    answer(&mut ws, &mut seq, turn, "m").await?;
    until(&host, "n-a", |s| s["last"] == seq).await?;
    let mut bad = stage.clone();
    bad["machine"] = json!("wrong");
    assert_eq!(handoff_call(&host, bad).await?.0, 409);
    // A confirmed running turn can finish normally after the person selects Replace.
    // A send before that point must not create a destination or consume the stage.
    assert_eq!(handoff_call(&host, stage.clone()).await?.0, 200);
    let early =
        json!({"action":"send","session":"n-a","revision":1,"operation":"early","text":"too soon"});
    assert_eq!(handoff_call(&host, early).await?.0, 409);
    ends(&mut ws, &mut seq, turn).await?;
    until(&host, "n-a", |s| s["last"] == seq).await?;
    assert_eq!(handoff_call(&host, stage.clone()).await?.0, 409);
    let cancel = json!({"action":"stage","session":"n-a","revision":1,"sources":[]});
    assert_eq!(handoff_call(&host, cancel.clone()).await?.0, 200);
    let mut restage = stage;
    restage["revision"] = json!(2);
    assert_eq!(handoff_call(&host, restage).await?.0, 200);
    assert_eq!(handoff_call(&host, cancel).await?.0, 409);
    let ordinary = json!({"tag":"prompt","session":"n-a","operation":"late","text":"no"});
    assert!(api(&host, &ordinary).await.is_err());
    let send =
        json!({"action":"send","session":"n-a","revision":3,"operation":"take","text":"carry"});
    let (code, body) = handoff_call(&host, send.clone()).await?;
    assert_eq!(code, 200, "{body}");
    let view: Value = serde_json::from_str(&body)?;
    assert_eq!(view["operation"], "take");
    assert_ne!(view["destination"], "n-a");
    let read = json!({"tag":"history","session":view["destination"]});
    assert!(api(&host, &read).await?["summary"]["continued_from"].is_null());
    let destination = api_reading(&host, &read, "handoff").await?;
    assert_eq!(destination["summary"]["fork_account"], "fixture");
    assert_eq!(destination["summary"]["continued_from"], "n-a");
    host.child.kill().await?;
    let host = Process::start(&cfg).await?;
    assert_eq!(handoff_call(&host, send.clone()).await?.1, body);
    let mut changed = send;
    changed["text"] = json!("other");
    assert_eq!(handoff_call(&host, changed).await?.0, 409);
    assert_eq!(
        handoff_call(
            &host,
            json!({"action":"resume","session":"n-a","revision":3})
        )
        .await?
        .0,
        200
    );
    let source = api_reading(&host, &json!({"tag":"history","session":"n-a"}), "handoff").await?;
    assert_eq!(source["summary"]["handoff_resumed"], true);
    host.stop().await
}

#[path = "copy_probes.rs"]
mod copy_probes;

#[path = "selection_probes.rs"]
mod selection_probes;

/// Its thread is in the home of the sign-in that the source began with.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_copy_begins_with_the_sign_in_of_its_source() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = setup(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    accounts::add_placement(root.path(), &mut cfg, true, "codex")?;
    fs::write(&path, cfg.to_string())?;
    let cfg = one_signin::shared(root.path(), path)?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    one_signin::installed(&mut ws).await?;
    let mut create = projects::create("n-a");
    create.as_object_mut().unwrap().remove("first");
    one_signin::placed(&host, "fixture", create).await?;
    let id = projects::request(&mut ws, "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-a", true).await?;
    let start = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(start["session"]["provider_auth_generation"], 1);
    one_signin::lived(&host, &mut ws, &start, "one", "ended").await?;

    one_signin::sign_in(&host, &mut ws, "all", "one").await?;
    assert_eq!(one_signin::applied(&mut ws).await?, 2);
    soon(&host, &fork("n-copy", None)).await?;
    let id = tree(&mut ws, "n-copy", "n-a").await?;
    reply(&mut ws, id, "/worktrees/n-copy", true).await?;
    let copy = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(copy["session"]["provider_auth_generation"], 1, "{copy}");
    assert_eq!(
        copy["session"]["native_fork"],
        json!({"agent_session_id":"thread-n-a"})
    );
    host.stop().await
}
