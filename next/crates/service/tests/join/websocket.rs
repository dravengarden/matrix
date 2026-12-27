use super::*;
use account_authority::{Authority, Clock, Login, Now, Step};
use machine_fake::{Machine, Store};
#[path = "policy.rs"]
mod settings;

struct Time;
impl Clock for Time {
    fn now(&self) -> Now {
        Now {
            boot: Some(
                fs::read_to_string("/proc/sys/kernel/random/boot_id")
                    .unwrap()
                    .trim()
                    .into(),
            ),
            up_ms: (fs::read_to_string("/proc/uptime")
                .unwrap()
                .split_whitespace()
                .next()
                .unwrap()
                .parse::<f64>()
                .unwrap()
                * 1000.) as u64,
            day_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64,
        }
    }
}
fn policy() -> account_authority::Policy {
    let mut policy = settings::policy();
    policy.own_login_allowed = true;
    policy.places = [account_authority::Place {
        machine: "fixture".into(),
        ..settings::place()
    }]
    .into();
    policy
}
fn account() -> Value {
    json!({"policy":policy(),"plugin":{},"place":policy().places.first(),"login":1,"admitted":true,
    "provider":"fixture","provider_account_id":"default","provider_version":"1","provider_generation_digest":"digest",
    "generation":"build","cwd":"/"})
}
#[test]
fn private_settings_required() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = setup(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    for key in ["places", "own_login_allowed"] {
        cfg["account"] = account();
        fs::write(&path, cfg.to_string())?;
        Config::read(&path)?;
        cfg["account"]["policy"]
            .as_object_mut()
            .unwrap()
            .remove(key);
        fs::write(&path, cfg.to_string())?;
        assert!(Config::read(&path).is_err());
    }
    Ok(())
}
fn prepare(root: &Path) -> Result<PathBuf> {
    prepare_for(root, "fixture")
}
fn prepare_for(root: &Path, provider: &str) -> Result<PathBuf> {
    let path = setup(root)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["account"] = account();
    let dir = root.join("provider");
    let manifest = dir.join("manifest.json");
    let mut plugin: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    plugin["id"] = json!(provider);
    fs::write(manifest, plugin.to_string())?;
    cfg["plugins"][1]["digest"] = json!(Directory::read(&dir)?.digest());
    let kind = if provider == "antigravity" {
        "antigravity"
    } else {
        "codex"
    };
    cfg["provider_kinds"] = json!({(Directory::read(&dir)?.digest()):kind});
    cfg["account"]["provider"] = json!(provider);
    let session = PathBuf::from(std::env::var("SESSION_FIXTURE")?).canonicalize()?;
    let replay = root.join("samples");
    fs::write(&replay, include_str!("replay.jsonl"))?;
    cfg["plugins"][0] = json!({"directory":session,"digest":Directory::read(&session)?.digest(),"replay":replay,
        "effects":{"start_worker":"lookup","write_prompt":"lookup","stop":"never_repeat","answer_permission":"never_repeat","notify":"never_repeat"}});
    fs::write(&path, cfg.to_string())?;
    ensure!(
        Command::new(BIN)
            .arg("--init")
            .arg(&path)
            .status()?
            .success()
    );
    let db = Journal::open(&root.join("ledger"), &root.join("witness"))?;
    let auth = Authority::new(db, Time);
    auth.open("fixture", policy(), &[], None).unwrap();
    auth.handover(
        "fixture",
        1,
        Step::OwnLogin {
            approval: "test".into(),
        },
    )
    .unwrap();
    auth.logged_in(
        "fixture",
        Login {
            machine: "fixture".into(),
            generation: 1,
        },
    )
    .unwrap();
    auth.close().unwrap();
    let expires = Time.now().day_ms / 1000 + 300;
    fs::write(
        root.join("auth/persons")
            .join(format!("{:x}", Sha256::digest(b"synthetic"))),
        json!({"issuer":cfg["signin"]["issuer"],"subject":"person","expires":expires}).to_string(),
    )?;
    Ok(path)
}
async fn api(host: &Process, command: &Value) -> Result<Value> {
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, reply) = host
        .request(service::PATH, Some(&command.to_string()), &headers)
        .await?;
    ensure!(status == 200, "{command} {status} {reply}");
    Ok(serde_json::from_str(&reply)?)
}
async fn send(socket: &mut Socket, frame: Value) -> Result<()> {
    socket
        .send(Message::Text(
            json!({"type":"runtime","frame":frame}).to_string().into(),
        ))
        .await?;
    Ok(())
}
fn snapshot(start: &Value) -> Value {
    json!({"session_id":start["session"]["session_id"],"worker_epoch":"w","generation":"build","launch":start["session"],"state":"running","last_runtime_seq":1,
        "delivery_controls":{"version":1,"next_checkpoint":false},"pending_permissions":[],"pending_prompt_count":0,"supports_current_turn":true,"drain_requested":false})
}
async fn event(socket: &mut Socket, seq: u64, body: Value) -> Result<()> {
    send(socket,json!({"type":"worker_event","session_id":"n-a","worker_epoch":"w","runtime_seq":seq,"event":body})).await
}
async fn command(
    socket: &mut Socket,
    store: &Store,
    fake: &mut Machine,
    kind: &str,
) -> Result<Value> {
    loop {
        let frame = read(socket).await.context(format!("waiting for {kind}"))?;
        if frame["frame"]["type"] != "core_command" {
            continue;
        }
        assert_eq!(frame["frame"]["command"]["command"], kind);
        let text = frame.to_string();
        let _record = store.guard().unwrap();
        std::future::poll_fn(|cx| account_authority::Stream::poll_write(fake, cx, text.as_bytes()))
            .await?;
        return Ok(frame["frame"]["command"].clone());
    }
}
#[tokio::test]
#[ignore = "requires the staged session Pack"]
async fn dispatch_across_kill() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    let mut host = Process::start(&cfg).await?;
    let (key, encryption) = enroll(&host, root.path()).await?;
    let store = Store::default();
    let mut fake = Machine::new(&store, None);
    let create = json!({"tag":"create","session":"n-a","operation":"one","provider":"fixture","first":"first text"});
    api(&host, &create).await?;
    // Recover the unclaimed start without another create.
    host.child.kill().await?;
    let mut host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    let start = command(&mut ws, &store, &mut fake, "ensure_session").await?;
    let mut worker = snapshot(&start);
    send(&mut ws, json!({"type":"snapshot","worker":worker})).await?;
    event(&mut ws, 1, json!({"event":"ready"})).await?;
    let prompt = command(&mut ws, &store, &mut fake, "prompt").await?;
    assert_eq!(prompt["content"][0]["text"], "first text");
    let id = &prompt["command_id"];
    // No proof reached the host before it died.
    host.child.kill().await?;
    drop(ws);
    let host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    api(&host, &create).await?;
    worker["last_runtime_seq"] = json!(2);
    send(&mut ws, json!({"type":"snapshot","worker":worker})).await?;
    event(
        &mut ws,
        2,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
    .await?;
    let second = json!({"tag":"prompt","session":"n-a","operation":"two","text":"queued"});
    let history = json!({"tag":"history","session":"n-a"});
    timeout(Duration::from_secs(4), async {
        while api(&host, &history).await?["items"][0]["state"]["tag"] != "running" {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    api(&host, &second).await?;
    event(&mut ws,3,json!({"event":"permission_request","request_id":"request","tool_call":{"title":"Continue?"},"options":[{"option_id":"yes"},{"option_id":"no"}]})).await?;
    let approve = json!({"tag":"approve","session":"n-a","operation":"approval","request":"request","epoch":1,"sequence":1,"option":"yes"});
    timeout(Duration::from_secs(4), async {
        while api(&host, &history).await?["items"][0]["state"]["approval"]["request"] != "request" {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    api(&host, &approve).await?;
    command(&mut ws, &store, &mut fake, "permission").await?;
    event(
        &mut ws,
        4,
        json!({"event":"permission_resolved","request_id":"request","option_id":"yes"}),
    )
    .await?;
    let stop = json!({"tag":"stop","session":"n-a","operation":"cancel","prompt":"one"});
    api(&host, &stop).await?;
    command(&mut ws, &store, &mut fake, "cancel_turn").await?;
    for request in [create, second, approve, stop] {
        api(&host, &request).await?;
    }
    assert!(
        timeout(
            Duration::from_millis(1100),
            command(&mut ws, &store, &mut fake, "cancel_turn")
        )
        .await
        .is_err()
    );
    assert_eq!(fake.commands().len(), 4);
    assert_eq!(api(&host, &history).await?["items"][1]["text"], "queued");
    host.stop().await
}

#[tokio::test]
#[ignore = "requires the staged session Pack"]
async fn no_account_stays_held() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = prepare(root.path())?;
    let mut config: Value = serde_json::from_slice(&fs::read(&path)?)?;
    config.as_object_mut().unwrap().remove("account");
    fs::write(&path, config.to_string())?;
    let host = Process::start(&path).await?;
    let answer=api(&host,&json!({"tag":"create","session":"n-a","operation":"one","provider":"fixture","first":"first text"})).await?;
    assert_eq!(answer["start"]["tag"], "held", "{answer}");
    assert_eq!(
        api(&host, &json!({"tag":"history","session":"n-a"})).await?["items"][0]["text"],
        "first text"
    );
    host.stop().await
}
async fn enroll(host: &Process, root: &Path) -> Result<(PathBuf, String)> {
    let key = root.join("key");
    let encryption = STANDARD.encode([1; 32]);
    let enrollment = serde_json::to_string(&EnrollmentRequest {
        token: TOKEN,
        public_key: &keypair(&key)?,
        encryption_public_key: &encryption,
    })?;
    assert_eq!(
        host.http("/api/machine/enroll", Some(&enrollment)).await?.0,
        200
    );
    Ok((key, encryption))
}

#[tokio::test]
#[ignore = "requires the staged session Pack"]
async fn suspension_ends_each_worker_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare_for(root.path(), "antigravity")?;
    let mut host = Process::start(&cfg).await?;
    let (key, encryption) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    let store = Store::default();
    let mut fake = Machine::new(&store, None);
    let mut workers = Vec::new();
    for session in ["n-a", "n-b", "n-c"] {
        api(
            &host,
            &json!({"tag":"create","session":session,"operation":"one","provider":"antigravity"}),
        )
        .await?;
        let start = command(&mut ws, &store, &mut fake, "ensure_session").await?;
        let worker = snapshot(&start);
        workers.push(worker.clone());
        if session != "n-c" {
            send(&mut ws, json!({"type":"snapshot","worker":worker})).await?;
            send(&mut ws,json!({"type":"worker_event","session_id":session,"worker_epoch":"w","runtime_seq":1,"event":{"event":"ready"}})).await?;
        }
    }
    api(
        &host,
        &json!({"tag":"prompt","session":"n-a","operation":"two","text":"test"}),
    )
    .await?;
    let prompt = command(&mut ws, &store, &mut fake, "prompt").await?;
    let id = &prompt["command_id"];
    event(
        &mut ws,
        2,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
    .await?;
    let detail = json!({"cowboy":{"antigravity_backend":{"class":"suspended"}}});
    event(&mut ws,3,json!({"event":"turn_ended","turn_id":id,"stop_reason":format!("error: antigravity_backend_refusal:suspended: {detail}")})).await?;
    let mut ended = Vec::new();
    for _ in 0..2 {
        ended.push(
            command(&mut ws, &store, &mut fake, "stop_session").await?["session_id"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    ended.sort();
    assert_eq!(ended, ["n-a", "n-b"]);
    host.child.kill().await?;
    drop(ws);
    // A damaged older session must not prevent dispatch for n-c on restart.
    let db = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
    db.write_with(|tx| {
        tx.execute(
            "INSERT INTO service_runs(session, revision, epoch) VALUES('n-0',1,1)",
            [],
        )?;
        tx.execute("INSERT INTO link_views VALUES('n-0',x'00')", [])?;
        Ok(())
    })?;
    drop(db);
    let host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    workers[0]["last_runtime_seq"] = json!(3);
    for worker in workers {
        send(&mut ws, json!({"type":"snapshot","worker":worker})).await?;
    }
    send(&mut ws,json!({"type":"worker_event","session_id":"n-c","worker_epoch":"w","runtime_seq":1,"event":{"event":"ready"}})).await?;
    assert_eq!(
        command(&mut ws, &store, &mut fake, "stop_session").await?["session_id"],
        "n-c"
    );
    assert!(
        timeout(
            Duration::from_millis(1100),
            command(&mut ws, &store, &mut fake, "stop_session")
        )
        .await
        .is_err()
    );
    host.stop().await
}

#[tokio::test]
#[ignore = "requires the staged session Pack"]
async fn person_ends_then_resumes_over_http() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    let host = Process::start(&cfg).await?;
    let (key, encryption) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    let store = Store::default();
    let mut fake = Machine::new(&store, None);
    let token = admin(&cfg, "issue", "host", "test").await?;
    let headers = format!("Authorization: Bearer {token}\r\n");
    let create = json!({"tag":"create","session":"n-a","operation":"one","provider":"fixture","first":"first text"});
    let (status, body) = host
        .request(service::PATH, Some(&create.to_string()), &headers)
        .await?;
    assert_eq!(status, 200, "{body}");
    let start = command(&mut ws, &store, &mut fake, "ensure_session").await?;
    let worker = snapshot(&start);
    send(&mut ws, json!({"type":"snapshot","worker":worker})).await?;
    event(&mut ws, 1, json!({"event":"ready"})).await?;
    let prompt = command(&mut ws, &store, &mut fake, "prompt").await?;
    let end = json!({"tag":"end_worker","operation":"end","session":"n-a","attempt_id":prompt["command_id"]});
    let resume = json!({"tag":"resume","operation":"resume","session":"n-a"});
    for request in [&end, &resume] {
        let (status, body) = host
            .request(service::PATH, Some(&request.to_string()), &headers)
            .await?;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("person required"), "{body}");
    }
    api(&host, &end).await?;
    api(&host, &end).await?;
    command(&mut ws, &store, &mut fake, "stop_session").await?;
    assert!(api(&host, &resume).await.is_err());
    event(&mut ws, 2, json!({"event":"status","state":"exited"})).await?;
    timeout(Duration::from_secs(4), async {
        while api(&host, &resume).await.is_err() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await?;
    api(&host, &resume).await?;
    let fresh = command(&mut ws, &store, &mut fake, "ensure_session").await?;
    assert_eq!(fresh["session"]["session_id"], "n-a");
    assert_eq!(fake.commands().len(), 4);
    assert!(
        timeout(
            Duration::from_millis(1100),
            command(&mut ws, &store, &mut fake, "ensure_session")
        )
        .await
        .is_err()
    );
    host.stop().await
}

// Two live turns. The refusal is in the first, the control is for the second.
#[tokio::test]
#[ignore = "requires the staged session Pack"]
async fn h1_controls_during_suspension() -> Result<()> {
    for control in ["stop", "reject", "allow"] {
        let root = tempfile::tempdir()?;
        let cfg = prepare_for(root.path(), "codex")?;
        let host = Process::start(&cfg).await?;
        let (key, encryption) = enroll(&host, root.path()).await?;
        let mut ws = online(&host, &key, &encryption).await?;
        let store = Store::default();
        let mut fake = Machine::new(&store, None);
        let mut turns = Vec::new();
        for session in ["n-a", "n-b"] {
            api(&host,&json!({"tag":"create","session":session,"operation":"first","provider":"codex","first":"text"})).await?;
            let start = command(&mut ws, &store, &mut fake, "ensure_session").await?;
            send(
                &mut ws,
                json!({"type":"snapshot","worker":snapshot(&start)}),
            )
            .await?;
            send(&mut ws,json!({"type":"worker_event","session_id":session,"worker_epoch":"w","runtime_seq":1,"event":{"event":"ready"}})).await?;
            let prompt = command(&mut ws, &store, &mut fake, "prompt").await?;
            let id = &prompt["command_id"];
            send(&mut ws,json!({"type":"worker_event","session_id":session,"worker_epoch":"w","runtime_seq":2,
                "event":{"event":"turn_started","turn_id":id,"command_id":id}})).await?;
            turns.push(id.clone());
        }
        let history = json!({"tag":"history","session":"n-b"});
        timeout(Duration::from_secs(4), async {
            while api(&host, &history).await?["items"][0]["state"]["tag"] != "running" {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        event(&mut ws,3,json!({"event":"turn_ended","turn_id":turns[0],"stop_reason":r#"error: Internal error: {"codexErrorInfo":"misalignmentPolicyViolation"}"#})).await?;
        let mut ended = Vec::new();
        for _ in 0..2 {
            ended.push(
                command(&mut ws, &store, &mut fake, "stop_session").await?["session_id"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
        }
        ended.sort();
        assert_eq!(ended, ["n-a", "n-b"]);
        if control == "stop" {
            api(
                &host,
                &json!({"tag":"stop","session":"n-b","operation":"halt","prompt":"first"}),
            )
            .await?;
            assert_eq!(
                command(&mut ws, &store, &mut fake, "cancel_turn").await?["session_id"],
                "n-b"
            );
        } else {
            // Option IDs are opaque. The recorded kind decides.
            send(&mut ws,json!({"type":"worker_event","session_id":"n-b","worker_epoch":"w","runtime_seq":3,
                "event":{"event":"permission_request","request_id":"ask","tool_call":{"title":"Continue?"},
                "options":[{"option_id":"deny","kind":"allow_once"},{"option_id":"other","kind":"reject_once"}]}})).await?;
            timeout(Duration::from_secs(4), async {
                while api(&host, &history).await?["items"][0]["state"]["approval"]["request"]
                    != "ask"
                {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Ok::<_, anyhow::Error>(())
            })
            .await??;
            let option = if control == "reject" { "other" } else { "deny" };
            api(&host,&json!({"tag":"approve","session":"n-b","operation":"choice","request":"ask","epoch":1,"sequence":1,"option":option})).await?;
            if control == "reject" {
                assert_eq!(
                    command(&mut ws, &store, &mut fake, "permission").await?["option_id"],
                    "other"
                );
            }
        }
        assert!(
            timeout(
                Duration::from_millis(1100),
                command(&mut ws, &store, &mut fake, "permission")
            )
            .await
            .is_err()
        );
        host.stop().await?;
    }
    Ok(())
}

#[test]
fn provider_kind_config() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = setup(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let digest = cfg["plugins"][1]["digest"].as_str().unwrap().to_owned();
    for kind in [
        "codex",
        "antigravity",
        "unknown",
        "claude",
        "Claude",
        "claude-code",
    ] {
        cfg["provider_kinds"] = json!({(digest.clone()):kind});
        fs::write(&path, cfg.to_string())?;
        assert_eq!(
            Config::read(&path).is_ok(),
            matches!(kind, "codex" | "antigravity"),
            "{kind}"
        );
    }
    cfg["provider_kinds"] = json!({"fixture":"codex"});
    fs::write(&path, cfg.to_string())?;
    assert!(Config::read(&path).is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "requires the staged session Pack"]
async fn provider_kind_required_at_intake_and_dispatch() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = prepare_for(root.path(), "codex")?;
    let host = Process::start(&path).await?;
    let (key, encryption) = enroll(&host, root.path()).await?;
    let create = json!({"tag":"create","session":"n-a","operation":"one","provider":"codex","first":"waiting"});
    api(&host, &create).await?;
    host.stop().await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    // Neither an installed name nor an approved sibling digest authorizes this version.
    for kinds in [None, Some(json!({("0".repeat(64)):"codex"}))] {
        if let Some(value) = kinds {
            cfg["provider_kinds"] = value;
        } else {
            cfg.as_object_mut().unwrap().remove("provider_kinds");
        }
        fs::write(&path, cfg.to_string())?;
        let host = Process::start(&path).await?;
        let mut ws = online(&host, &key, &encryption).await?;
        for body in [
            json!({"tag":"create","session":"n-b","operation":"two","provider":"codex"}),
            json!({"tag":"prompt","session":"n-a","operation":"three","text":"next"}),
            json!({"tag":"resume","session":"n-a","operation":"four"}),
            json!({"tag":"approve","session":"n-a","operation":"five","request":"ask","epoch":1,"sequence":1,"option":"yes"}),
        ] {
            let error = api(&host, &body).await.unwrap_err();
            assert!(
                error.to_string().contains("provider not admitted"),
                "{error}"
            );
        }
        let store = Store::default();
        let mut fake = Machine::new(&store, None);
        assert!(
            timeout(
                Duration::from_millis(1100),
                command(&mut ws, &store, &mut fake, "ensure_session")
            )
            .await
            .is_err()
        );
        assert_eq!(
            api(&host, &json!({"tag":"history","session":"n-a"})).await?["items"][0]["text"],
            "waiting"
        );
        host.stop().await?;
    }
    Ok(())
}

#[path = "websocket_workers.rs"]
mod workers;
