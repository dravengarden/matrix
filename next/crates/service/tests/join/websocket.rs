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
            day_ms: clock::wall()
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
    slow_guest::relax(&mut policy);
    policy
}
mod native;
const UUID: &str = "11111111-2222-3333-4444-555555555555";
fn account() -> Value {
    json!({"policy":policy(),"plugin":{},"place":policy().places.first(),"provider_directory":"/fixture","provider_policy":"/grant","auth_contract_fingerprint":"native","admitted":true,
    "provider":"codex","provider_account_id":UUID,"provider_version":"1","provider_generation_digest":"digest",
    "generation":"build","cwd":"/"})
}
#[test]
fn private_settings_required() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = setup(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    for bad in ["default", "not-a-uuid"] {
        cfg["account"] = account();
        cfg["account"]["provider_account_id"] = json!(bad);
        fs::write(&path, cfg.to_string())?;
        assert!(Config::read(&path).is_err());
    }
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
    prepare_for(root, "codex")
}
fn prepare_for(root: &Path, provider: &str) -> Result<PathBuf> {
    setup_account(root, provider, true)
}
fn setup_account(root: &Path, provider: &str, seed: bool) -> Result<PathBuf> {
    let session = PathBuf::from(std::env::var("SESSION_FIXTURE")?).canonicalize()?;
    initialize_account(root, provider, seed, Path::new(BIN), &session)
}

/// The Machine "fixture" runs the program, and "hands" has the files.
fn files_elsewhere(provider: &str) -> [(&'static str, Value); 3] {
    let token = |text: &str| json!(format!("{:x}", Sha256::digest(text)));
    let digest = format!("sha256:{}", "a".repeat(64));
    [
        (
            "machines",
            json!({"fixture":token(TOKEN),"hands":token("hands-token")}),
        ),
        (
            "projects",
            json!([{"name":"demo","machine":"hands","source_path":"/source"}]),
        ),
        (
            "heads",
            json!({"fixture":{"providers":[provider],"hands":{"hands":digest}}}),
        ),
    ]
}
fn initialize_account(
    root: &Path,
    provider: &str,
    seed: bool,
    binary: &Path,
    session: &Path,
) -> Result<PathBuf> {
    let path = setup(root)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["account"] = account();
    let dir = root.join("provider");
    let manifest = dir.join("manifest.json");
    let mut plugin: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    let (version, digest) = if matches!(provider, "antigravity" | "claude-code") {
        native::named(root, provider)?
    } else {
        native::package(root)?
    };
    cfg["account"]["provider_directory"] = json!(root);
    cfg["account"]["provider_policy"] = json!(root.join("grant"));
    cfg["account"]["provider_generation_digest"] = json!(digest);
    cfg["account"]["provider_version"] = version.clone();
    cfg["plugins"][1]["effects"] = json!({"start_worker":"lookup","login":"never_repeat"});
    plugin["version"] = version.clone();
    plugin["requested_rights"] = json!(["start_worker", "login"]);
    plugin["id"] = json!(provider);
    fs::write(manifest, plugin.to_string())?;
    cfg["plugins"][1]["digest"] = json!(Directory::read(&dir)?.digest());
    let kind = match provider {
        "antigravity" => "antigravity",
        "claude-code" => "claude",
        _ => "codex",
    };
    cfg["provider_kinds"] = json!({(Directory::read(&dir)?.digest()):kind});
    cfg["account"]["provider"] = json!(provider);
    let mut rules = policy();
    let mut approval = "test".to_owned();
    if provider == "claude-code" {
        // An account of its own takes the reviewed policy and nothing else.
        let places = std::mem::take(&mut rules.places);
        rules = serde_json::from_str(include_str!("../../../../host/accounts/claude-own.json"))?;
        rules.places = places;
        approval = format!("fresh:{UUID}:fixture");
        cfg["account"]["policy"] = json!(rules);
        // As the service does for the first sign-in of its person.
        rules.own_login_allowed = true;
        cfg["account"]["fresh_subscription"] = json!(true);
        for switch in ["settings_providers", "settings_login", "session_login"] {
            cfg[switch] = json!(true);
        }
        cfg["machine_browsers"] = json!({"fixture":"fixture"});
        // No ledger starts without the Machine that alone may serve it, and
        // there the program is away from its files.
        cfg["floors"] = json!({"fixture":crate::floor::set_for(root, "anthropic")?});
        for (name, part) in files_elsewhere(provider) {
            cfg[name] = part;
        }
    }
    let replay = root.join("samples");
    fs::write(&replay, include_str!("replay.jsonl"))?;
    cfg["plugins"][0] = json!({"directory":session,"digest":Directory::read(session)?.digest(),"replay":replay,
        "effects":{"start_worker":"lookup","write_prompt":"lookup","stop":"never_repeat","answer_permission":"never_repeat","notify":"never_repeat"}});
    fs::write(&path, cfg.to_string())?;
    stand::init(binary, &path)?;
    if seed {
        let db = Journal::open(&root.join("ledger"), &root.join("witness"))?;
        let method = match provider {
            "antigravity" => "google-subscription",
            "claude-code" => "claude-subscription",
            _ => "chatgpt-subscription",
        };
        db.write_with(|tx|{
            tx.execute_batch(include_str!("../../../service-core/src/host/login/schema.sql"))?;
            let binding=json!({"machine":"fixture","provider":provider,"account_id":UUID,"method":method,
                "provider_version":version,"generation_digest":digest,"fingerprint":"native"});
            tx.execute("INSERT INTO native_logins VALUES('fixture','login',1,?,'person:person',0,'completed',?)",
                (binding.to_string(),format!("{:x}",Sha256::digest(b"subject"))))?;
            Ok(())
        })?;
        let auth = Authority::new(db, Time);
        auth.open("fixture", rules, &[], None).unwrap();
        auth.handover("fixture", 1, Step::OwnLogin { approval })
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
    }
    let expires = Time.now().day_ms / 1000 + 300;
    fs::write(
        root.join("auth/persons")
            .join(format!("{:x}", Sha256::digest(b"synthetic"))),
        json!({"issuer":cfg["signin"]["issuer"],"subject":"person","expires":expires}).to_string(),
    )?;
    Ok(path)
}
/// Like the page: a busy session is asked again with the same operation.
/// Nothing was stored yet: the same operation may come again.
fn later(error: &anyhow::Error) -> bool {
    let error = error.to_string();
    error.contains("not accepted: session busy")
        || error.contains("previous input still pending, command not sent")
}
async fn api(host: &Process, command: &Value) -> Result<Value> {
    let mut last = api_once(host, command).await;
    for () in asking() {
        if !last.as_ref().is_err_and(later) {
            break;
        }
        clock::sleep(Duration::from_millis(20)).await;
        last = api_once(host, command).await;
    }
    last
}
async fn api_once(host: &Process, command: &Value) -> Result<Value> {
    api_reading(
        host,
        command,
        "files,commands,muted,paused,drafts,clear,tree,changes,calls,forked,answers",
    )
    .await
}
/// The page says which newer fields of a row it can read.
async fn api_reading(host: &Process, command: &Value, fields: &str) -> Result<Value> {
    let headers = format!(
        "Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n{}: {fields}\r\n",
        service::http::READS
    );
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
        "delivery_controls":{"version":1,"next_checkpoint":false},"pending_permissions":[],"background_tasks":0,"pending_prompt_count":0,"supports_current_turn":true,"drain_requested":false})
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
#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn dispatch_across_kill() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    let mut host = Process::start(&cfg).await?;
    let (key, encryption) = enroll(&host, root.path()).await?;
    let store = Store::default();
    let mut fake = Machine::new(&store, None);
    let create = json!({"tag":"create","session":"n-a","operation":"one","provider":"codex","first":"first text"});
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
    awaited(async {
        while api(&host, &history).await?["items"][0]["state"]["tag"] != "running" {
            clock::sleep(Duration::from_millis(25)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
    api(&host, &second).await?;
    event(&mut ws,3,json!({"event":"permission_request","request_id":"request","tool_call":{"title":"Continue?"},"options":[{"optionId":"yes"},{"optionId":"no"}]})).await?;
    let approve = json!({"tag":"approve","session":"n-a","operation":"approval","request":"request","epoch":1,"sequence":1,"option":"yes"});
    awaited(async {
        while api(&host, &history).await?["items"][0]["state"]["approval"]["request"] != "request" {
            clock::sleep(Duration::from_millis(25)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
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

#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn no_account_stays_held() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = prepare(root.path())?;
    let mut config: Value = serde_json::from_slice(&fs::read(&path)?)?;
    config.as_object_mut().unwrap().remove("account");
    fs::write(&path, config.to_string())?;
    let host = Process::start(&path).await?;
    let answer=api(&host,&json!({"tag":"create","session":"n-a","operation":"one","provider":"codex","first":"first text"})).await?;
    assert_eq!(answer["start"]["tag"], "held", "{answer}");
    assert_eq!(
        api(&host, &json!({"tag":"history","session":"n-a"})).await?["items"][0]["text"],
        "first text"
    );
    host.stop().await
}
pub(super) async fn enroll(host: &Process, root: &Path) -> Result<(PathBuf, String)> {
    let key = root.join("key");
    // A network rule names the key, so it may be there already.
    let public = if key.exists() {
        fs::read_to_string(key.with_extension("pub"))?
            .trim()
            .to_owned()
    } else {
        keypair(&key)?
    };
    let encryption = STANDARD.encode([1; 32]);
    let enrollment = serde_json::to_string(&EnrollmentRequest {
        token: TOKEN,
        public_key: &public,
        encryption_public_key: &encryption,
    })?;
    assert_eq!(
        host.http("/api/machine/enroll", Some(&enrollment)).await?.0,
        200
    );
    Ok((key, encryption))
}

#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn suspension_survives_restart_without_deleting_workers() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare_for(root.path(), "codex")?;
    let mut host = Process::start(&cfg).await?;
    let (key, encryption) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    let store = Store::default();
    let mut fake = Machine::new(&store, None);

    for session in ["n-a", "n-b", "n-c"] {
        api(
            &host,
            &json!({"tag":"create","session":session,"operation":"one","provider":"codex"}),
        )
        .await?;
        let start = command(&mut ws, &store, &mut fake, "ensure_session").await?;
        let worker = snapshot(&start);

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
    event(&mut ws,3,json!({"event":"turn_ended","turn_id":id,"stop_reason":r#"error: Internal error: {"codexErrorInfo":"misalignmentPolicyViolation"}"#})).await?;
    let holds = wait_holds(&host).await?;
    assert!(holds.iter().any(|h| h["releasable"] == true));
    api(&host,&json!({"tag":"create","session":"n-new","operation":"create","provider":"codex","first":"held"})).await?;
    let history = json!({"tag":"history","session":"n-new"});
    assert_eq!(
        api(&host, &history).await?["summary"]["start"]["tag"],
        "held"
    );
    let mut sleeping = std::collections::BTreeSet::new();
    for _ in 0..2 {
        let sleep = command(&mut ws, &store, &mut fake, "hibernate_session").await?;
        sleeping.insert(sleep["session_id"].as_str().unwrap().to_owned());
    }
    assert_eq!(sleeping, ["n-a".to_owned(), "n-b".to_owned()].into());
    assert!(
        timeout(
            Duration::from_millis(1100),
            command(&mut ws, &store, &mut fake, "ensure_session")
        )
        .await
        .is_err()
    );
    host.stop().await?;
    host = Process::start(&cfg).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    assert_eq!(wait_holds(&host).await?, holds);
    for hold in holds {
        let mut body = json!({"tag":"release","id":hold["id"],"reason":"wrong"});
        assert!(account_request(&host, body.clone()).await.is_err());
        body["reason"] = hold["reason"].clone();
        account_request(&host, body.clone()).await?;
        assert!(account_request(&host, body).await.is_err());
    }
    assert_eq!(
        command(&mut ws, &store, &mut fake, "ensure_session").await?["session"]["session_id"],
        "n-new"
    );
    host.stop().await?;
    Ok(())
}
#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn history_targets_the_exact_worker_for_hibernation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = prepare(root.path())?;
    let host = Process::start(&cfg).await?;
    let (key, encryption) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    let store = Store::default();
    let mut fake = Machine::new(&store, None);
    let token = admin(&cfg, "issue", "host", "test").await?;
    let headers = format!("Authorization: Bearer {token}\r\n");
    let create = json!({"tag":"create","session":"n-a","operation":"one","provider":"codex","first":"first text"});
    let (status, body) = host
        .request(service::PATH, Some(&create.to_string()), &headers)
        .await?;
    assert_eq!(status, 200, "{body}");
    let start = command(&mut ws, &store, &mut fake, "ensure_session").await?;
    let worker = snapshot(&start);
    send(&mut ws, json!({"type":"snapshot","worker":worker})).await?;
    event(&mut ws, 1, json!({"event":"ready"})).await?;
    let prompt = command(&mut ws, &store, &mut fake, "prompt").await?;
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
    loop {
        let msg = read(&mut ws).await?;
        if msg["frame"]["type"] == "ack" && msg["frame"]["runtime_seq"] == 3 {
            break;
        }
    }
    let end = json!({"tag":"end_worker","operation":"end","session":"n-a","attempt_id":prompt["command_id"]});
    let resume = json!({"tag":"resume","operation":"resume","session":"n-a"});
    for request in [&end, &resume] {
        let (status, body) = host
            .request(service::PATH, Some(&request.to_string()), &headers)
            .await?;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("person required"), "{body}");
    }
    let history = json!({"tag":"history","session":"n-a"});
    let page = api(&host, &history).await?;
    assert_eq!(
        page["summary"]["worker"]["attempt_id"], prompt["command_id"],
        "{page}"
    );
    assert_eq!(page["summary"]["worker"]["state"], "available");
    let (_, agent) = host
        .request(service::PATH, Some(&history.to_string()), &headers)
        .await?;
    assert!(
        serde_json::from_str::<Value>(&agent)?["summary"]
            .get("worker")
            .is_none()
    );
    api(&host, &end).await?;
    let sleep = command(&mut ws, &store, &mut fake, "hibernate_session").await?;
    assert_eq!(sleep["expected_worker_epoch"], "w");
    assert_eq!(
        api(&host, &history).await?["summary"]["worker"]["state"],
        "ending"
    );
    let mut ended = snapshot(&start);
    ended["last_runtime_seq"] = json!(3);
    ended["state"] = json!("exited");
    ended["exit_detail"] = json!("hibernated");
    send(&mut ws, json!({"type":"snapshot","worker":ended})).await?;
    awaited(async {
        while api(&host, &history).await?["summary"]["worker"]["state"] != "ended" {
            clock::sleep(Duration::from_millis(30)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
    host.stop().await?;
    Ok(())
}

#[tasks::test]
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
        awaited(async {
            while api(&host, &history).await?["items"][0]["state"]["tag"] != "running" {
                clock::sleep(Duration::from_millis(25)).await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await
        .with_context(|| format!("running before {control}"))?;
        event(&mut ws,3,json!({"event":"turn_ended","turn_id":turns[0],"stop_reason":r#"error: Internal error: {"codexErrorInfo":"misalignmentPolicyViolation"}"#})).await?;
        wait_holds(&host).await?;
        // Suspension now requests both controls before any manual action.
        let mut seen = std::collections::BTreeSet::new();
        while seen.len() < 2 {
            let msg = read(&mut ws)
                .await
                .with_context(|| format!("automatic controls {control}, seen {seen:?}"))?;
            if msg["frame"]["type"] != "core_command" {
                continue;
            }
            let cmd = &msg["frame"]["command"];
            let kind = cmd["command"].as_str().unwrap();
            assert!(
                matches!(
                    (kind, cmd["session_id"].as_str()),
                    ("cancel_turn", Some("n-b")) | ("hibernate_session", Some("n-a"))
                ),
                "{cmd}"
            );
            assert!(seen.insert(kind.to_string()));
        }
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
                "options":[{"optionId":"deny","kind":"allow_once"},{"optionId":"other","kind":"reject_once"}]}})).await?;
            awaited(async {
                while api(&host, &history).await?["items"][0]["state"]["approval"]["request"]
                    != "ask"
                {
                    clock::sleep(Duration::from_millis(25)).await;
                }
                Ok::<_, anyhow::Error>(())
            })
            .await
            .with_context(|| format!("approval before {control}"))?;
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
            matches!(kind, "codex" | "antigravity")
                || kind == "claude" && cfg!(feature = "claude-open"),
            "{kind}"
        );
    }
    cfg["provider_kinds"] = json!({"fixture":"codex"});
    fs::write(&path, cfg.to_string())?;
    assert!(Config::read(&path).is_err());
    Ok(())
}

/// The account that moves from another service. An ordinary build refuses it
/// in every form, an opened one accepts only the reviewed form.
#[test]
fn moved_account_config() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = setup(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let hash = "a".repeat(64);
    let place = json!(policy().places.first());
    cfg["machines"]["code"] = json!(format!("{:x}", Sha256::digest(b"code-token")));
    cfg["floors"] = json!({"fixture":{"path":"/floor","digest":hash,"anthropic":true}});
    cfg["execution"] = json!({"worker":"fixture","code":"code","service":SERVICE_ID,"workspace":"project","source_path":"/source","executor_digest":format!("sha256:{hash}")});
    cfg["account"] = account();
    cfg["account"]["provider"] = json!("claude-code");
    cfg["account"]["admitted"] = json!(false);
    cfg["account"]["policy"] =
        serde_json::from_str(include_str!("../../../../host/accounts/claude-code.json"))?;
    cfg["account"]["policy"]["places"] = json!([place]);
    let accepted = |cfg: &Value| -> Result<bool> {
        fs::write(&path, cfg.to_string())?;
        Ok(Config::read(&path).is_ok())
    };
    assert_eq!(accepted(&cfg)?, cfg!(feature = "claude-open"));
    let mut pair = cfg.clone();
    pair["account"]["fresh_subscription"] = json!(true);
    pair["account"]["policy"] =
        serde_json::from_str(include_str!("../../../../host/accounts/claude-own.json"))?;
    pair["account"]["policy"]["places"] = json!([place]);
    let mut other = pair["account"].clone();
    other["provider_account_id"] = json!(accounts::SECOND);
    pair["accounts"] = json!({"other":other});
    pair["machine_browsers"] = json!({"fixture":"fixture","other":"fixture"});
    for switch in ["settings_providers", "settings_login", "session_login"] {
        pair[switch] = json!(true);
    }
    assert_eq!(
        accepted(&pair)?,
        cfg!(feature = "claude-open"),
        "two fresh accounts"
    );
    for (path, value) in [
        ("/accounts/other/provider_account_id", json!(UUID)),
        ("/machine_browsers/other", json!("code")),
        ("/session_login", json!(false)),
    ] {
        let mut bad = pair.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(!accepted(&bad)?, "{path}");
    }
    pair["account"]["admitted"] = json!(true);
    assert_eq!(accepted(&pair)?, cfg!(feature = "claude-open"));
    pair["account"]["claude_handover"] = json!(1);
    assert!(!accepted(&pair)?, "mixed ownership");
    pair["account"]
        .as_object_mut()
        .unwrap()
        .remove("claude_handover");
    pair["execution"]["worker_service"] = json!(format!("svc-{}", "b".repeat(32)));
    assert!(!accepted(&pair)?, "borrowed worker");
    let mut open = cfg.clone();
    open["account"]["admitted"] = json!(true);
    assert!(!accepted(&open)?, "pre-lock open settings");
    open["account"]["claude_handover"] = json!(0);
    assert!(!accepted(&open)?, "zero handover");
    open["account"]["claude_handover"] = json!(1);
    assert_eq!(accepted(&open)?, cfg!(feature = "claude-open"));
    cfg["execution"]["worker_service"] = json!(format!("svc-{}", "b".repeat(32)));
    assert_eq!(accepted(&cfg)?, cfg!(feature = "claude-open"));
    type Change = fn(&mut Value);
    let changes: [(&str, Change); 11] = [
        ("own service", |c| {
            c["execution"]["worker_service"] = json!(SERVICE_ID);
        }),
        ("no service ID", |c| {
            c["execution"]["worker_service"] = json!("svc-first");
        }),
        ("alias", |c| c["account"]["provider"] = json!("claude")),
        ("no relay", |c| {
            c.as_object_mut().unwrap().remove("execution");
        }),
        ("local code", |c| c["execution"]["code"] = json!("fixture")),
        ("no floor", |c| c["floors"] = json!({})),
        ("other floor", |c| {
            c["floors"]["fixture"]["anthropic"] = json!(false);
        }),
        ("two sessions", |c| {
            c["account"]["policy"]["limits"]["sessions_at_once"] = json!(2);
        }),
        ("own login", |c| {
            c["account"]["policy"]["own_login_allowed"] = json!(true);
        }),
        ("restart", |c| {
            c["account"]["policy"]["alone"]["restarts"] = json!(1);
        }),
        ("default account", |c| {
            c["account"]["provider_account_id"] = json!("default");
        }),
    ];
    for (name, change) in changes {
        let mut bad = cfg.clone();
        change(&mut bad);
        assert!(!accepted(&bad)?, "{name}");
    }
    Ok(())
}

/// A worker Machine without files, with its accounts and the Machines that
/// hold the projects.
#[test]
fn head_config() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = setup(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let token = |name: &str| json!(format!("{:x}", Sha256::digest(name)));
    let digest = format!("sha256:{}", "a".repeat(64));
    for name in ["one", "two"] {
        cfg["machines"][name] = token(name);
    }
    cfg["account"] = account();
    cfg["projects"] = json!([
        {"name":"alpha","machine":"one","source_path":"/alpha"},
        {"name":"beta","machine":"two","source_path":"/beta"},
        {"name":"gamma","machine":"one","source_path":"/gamma"}]);
    cfg["heads"] = json!({"fixture":{"providers":["codex"],"hands":{"one":digest,"two":digest}}});
    let accepted = |cfg: &Value| -> Result<bool> {
        fs::write(&path, cfg.to_string())?;
        Ok(Config::read(&path).is_ok())
    };
    assert!(accepted(&cfg)?);
    type Change = fn(&mut Value);
    let changes: [(&str, Change); 10] = [
        ("no such head", |c| {
            c["heads"]["none"] = c["heads"]["fixture"].clone();
        }),
        ("no such hands", |c| {
            c["heads"]["fixture"]["hands"] = json!({"none":format!("sha256:{}", "a".repeat(64))});
        }),
        ("no hands", |c| {
            c["heads"]["fixture"]["hands"] = json!({});
        }),
        ("its own hands", |c| {
            c["heads"]["fixture"]["hands"]["fixture"] = json!(format!("sha256:{}", "a".repeat(64)));
        }),
        ("bad executor", |c| {
            c["heads"]["fixture"]["hands"]["one"] = json!("sha256:x");
        }),
        ("no provider", |c| {
            c["heads"]["fixture"]["providers"] = json!([]);
        }),
        ("unknown provider", |c| {
            c["heads"]["fixture"]["providers"] = json!(["grok"]);
        }),
        ("account of another provider", |c| {
            c["heads"]["fixture"]["providers"] = json!(["antigravity"]);
        }),
        ("a project on the head", |c| {
            c["projects"][0]["machine"] = json!("fixture");
        }),
        ("beside the dedicated Machine", |c| {
            c["execution"] = json!({"worker":"fixture","code":"one","service":SERVICE_ID,"workspace":"alpha",
                "source_path":"/alpha","executor_digest":format!("sha256:{}", "a".repeat(64))});
        }),
    ];
    for (name, change) in changes {
        let mut bad = cfg.clone();
        change(&mut bad);
        assert!(!accepted(&bad)?, "{name}");
    }
    // A Claude account of its own runs there, in an opened build only.
    let place = json!(policy().places.first());
    cfg["heads"]["fixture"]["providers"] = json!(["claude-code"]);
    cfg["floors"] = json!({"fixture":{"path":"/floor","digest":"a".repeat(64),"anthropic":true}});
    for switch in ["settings_providers", "settings_login", "session_login"] {
        cfg[switch] = json!(true);
    }
    cfg["account"]["provider"] = json!("claude-code");
    cfg["account"]["fresh_subscription"] = json!(true);
    cfg["account"]["policy"] =
        serde_json::from_str(include_str!("../../../../host/accounts/claude-own.json"))?;
    cfg["account"]["policy"]["places"] = json!([place]);
    assert_eq!(accepted(&cfg)?, cfg!(feature = "claude-open"));
    // A head has no screen: the browser of the sign-in may be elsewhere.
    cfg["machine_browsers"] = json!({cfg["scope"].as_str().unwrap():"one"});
    assert_eq!(accepted(&cfg)?, cfg!(feature = "claude-open"));
    cfg["account"]["fresh_subscription"] = json!(false);
    assert!(!accepted(&cfg)?, "another service may still own it");
    Ok(())
}

/// The Machine of the moved account is one exact ID. A second Machine takes
/// neither the account nor the permission, however similar its name is.
#[test]
fn a_similar_machine_never_gets_the_moved_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = setup(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let hash = "a".repeat(64);
    let place = json!(policy().places.first());
    let token = |name: &str| json!(format!("{:x}", Sha256::digest(name)));
    cfg["machines"]["code"] = token("code-token");
    cfg["floors"] = json!({"fixture":{"path":"/floor","digest":hash,"anthropic":true}});
    cfg["execution"] = json!({"worker":"fixture","code":"code","service":SERVICE_ID,"workspace":"project","source_path":"/source","executor_digest":format!("sha256:{hash}")});
    cfg["account"] = account();
    cfg["account"]["provider"] = json!("claude-code");
    cfg["account"]["claude_handover"] = json!(1);
    cfg["account"]["policy"] =
        serde_json::from_str(include_str!("../../../../host/accounts/claude-code.json"))?;
    cfg["account"]["policy"]["places"] = json!([place]);
    let read = |cfg: &Value| -> Result<Option<String>> {
        fs::write(&path, cfg.to_string())?;
        Ok(Config::read(&path).err().map(|e| format!("{e:#}")))
    };
    for name in ["fixture-2", "fixture-us", "fixtur", "Fixture", "a-fixture"] {
        // Registered as an ordinary Machine it changes nothing.
        let mut both = cfg.clone();
        both["machines"][name] = token(name);
        both["floors"][name] = json!({"path":"/other","digest":"b".repeat(64)});
        assert_eq!(read(&both)?.is_none(), cfg!(feature = "claude-open"));
        type Change = fn(&mut Value, &str);
        let changes: [(Change, &str); 4] = [
            (
                |c, name| {
                    for place in ["/account/place", "/account/policy/places/0"] {
                        c.pointer_mut(place).unwrap()["machine"] = json!(name);
                    }
                    c["execution"]["worker"] = json!(name);
                },
                "Anthropic Machine mismatch",
            ),
            (
                |c, name| {
                    c["floors"]["fixture"]["anthropic"] = json!(false);
                    c["floors"][name]["anthropic"] = json!(true);
                },
                "Anthropic Machine mismatch",
            ),
            (
                |c, name| c["floors"][name]["anthropic"] = json!(true),
                "Only one Machine may serve Anthropic",
            ),
            (
                |c, name| c["machines"][name] = c["machines"]["fixture"].clone(),
                "repeated token digest",
            ),
        ];
        for (change, why) in changes {
            let mut bad = both.clone();
            change(&mut bad, name);
            let error = read(&bad)?.with_context(|| format!("{name} accepted, no {why}"))?;
            assert!(error.contains(why), "{name}: {error}");
        }
    }
    Ok(())
}

#[tasks::test]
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

#[path = "accounts.rs"]
pub(super) mod accounts;
#[path = "one_signin.rs"]
mod one_signin;
#[path = "websocket_workers.rs"]
mod workers;

async fn account_request(host: &Process, body: Value) -> Result<Value> {
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (code, text) = host
        .request("/v1/account", Some(&body.to_string()), &headers)
        .await?;
    ensure!(code == 200, "account {code}: {text}");
    Ok(serde_json::from_str(&text)?)
}

async fn wait_holds(host: &Process) -> Result<Vec<Value>> {
    awaited(async {
        loop {
            let reply = account_request(host, json!({"tag":"status"})).await?;
            let holds = reply["holds"].as_array().unwrap();
            if !holds.is_empty() {
                return Ok(holds.clone());
            }
            clock::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
}

#[tasks::test]
#[ignore = "requires the staged session Pack and source manifests"]
async fn installed_behavior_allows_ready() -> Result<()> {
    for provider in ["codex", "antigravity"] {
        let root = tempfile::tempdir()?;
        let cfg = prepare_for(root.path(), "codex")?;
        let host = Process::start(&cfg).await?;
        let (key, encryption) = enroll(&host, root.path()).await?;
        let mut ws = online(&host, &key, &encryption).await?;
        let store = Store::default();
        let mut fake = Machine::new(&store, None);
        api(&host,&json!({"tag":"create","session":"n-a","operation":"first","provider":"codex","first":"hello"})).await?;
        let start = command(&mut ws, &store, &mut fake, "ensure_session").await?;
        let mut worker = snapshot(&start);
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../plugins")
            .join(provider)
            .join("provider.json");
        let manifest: Value = serde_json::from_slice(&fs::read(source)?)?;
        let mut behavior = manifest["runtime"]["behavior"].clone();
        // Provider SDK defaults are explicit on the Machine wire.
        for rule in behavior["error_rules"].as_array_mut().unwrap() {
            for field in ["keep_worker_alive", "retry_once_without_visible_update"] {
                rule.as_object_mut()
                    .unwrap()
                    .entry(field)
                    .or_insert(json!(false));
            }
        }
        assert!(behavior.is_object());
        worker["launch"]["provider_behavior"] = behavior;
        send(&mut ws, json!({"type":"snapshot","worker":worker})).await?;
        event(&mut ws, 1, json!({"event":"ready"})).await?;
        command(&mut ws, &store, &mut fake, "prompt").await?;
        host.stop().await?;
    }
    Ok(())
}

#[tasks::test]
#[ignore = "requires staged session Pack"]
async fn only_people_administer_the_live_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = setup_account(root.path(), "codex", false)?;
    let host = Process::start(&cfg).await?;
    let (key, encryption) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    let open = json!({"tag":"open","number":1,"approval":"own login"});
    let login = json!({"tag":"begin_login","operation":"first"});
    let query = json!({"tag":"login_status"});
    let cancel = json!({"tag":"cancel_login","request_id":"first"});
    let code = json!({"tag":"submit_login_code","request_id":"first","code":"private"});
    let brake = json!({"tag":"brake_seen"});
    let status = json!({"tag":"status"});
    let back = json!({"tag":"handover","number":1,"step":r#"{"step":"given_back"}"#});
    let release = json!({"tag":"release","id":"1","reason":"hold"});
    for kind in ["host", "session"] {
        let token = admin(&cfg, "issue", kind, "test").await?;
        for body in [
            &status, &open, &login, &query, &cancel, &code, &brake, &back, &release,
        ] {
            assert_eq!(
                host.request(
                    "/v1/account",
                    Some(&body.to_string()),
                    &format!("Authorization: Bearer {token}\r\n")
                )
                .await?
                .0,
                403
            );
        }
    }
    let initial = account_request(&host, status.clone()).await?;
    assert_eq!(initial["login_confirmed"], false);
    assert_ne!(initial["owner"], "new");
    assert_eq!(account_request(&host, open).await?["owner"], "new");
    assert!(
        account_request(&host, json!({"tag":"login","generation":2}))
            .await
            .is_err()
    );
    let version =
        serde_json::from_slice::<Value>(&fs::read(root.path().join("manifest.json"))?)?["version"]
            .clone();
    let digest = format!("sha256:{:x}", Sha256::digest(b"generation"));
    let inventory = json!({"type":"event","event":{"event":"plugin_inventory","observed_at_ms":1,"plugins":[{
        "plugin_id":"codex","plugin_version":version,"plugin_kind":"agent_provider","generation_digest":digest,
        "contract_fingerprint":"contract","state":"active","active_session_leases":0,"replica_state":"absent","materialization_state":"not_installed"}]}});
    ws.send(Message::Text(inventory.to_string().into())).await?;
    let receipt = awaited(async {
        loop {
            if let Ok(v) = account_request(&host, login.clone()).await {
                return v;
            }
            clock::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert_eq!(receipt["login"]["state"], "sent");
    let begin = read(&mut ws).await?;
    assert_eq!(begin["command"]["command"], "begin_native_login");
    assert_eq!(begin["command"]["account_id"], UUID);
    assert_eq!(begin["command"]["spec"]["generation"], 1);
    assert_eq!(begin["command"]["spec"]["method"], "chatgpt-subscription");
    let completion = json!({"type":"event","event":{"event":"native_profile_completed","profile":{
        "account_id":UUID,"provider_id":"codex","request_id":"first","generation":1,
        "method":"chatgpt-subscription","provider_version":version,"generation_digest":digest,
        "auth_contract_fingerprint":"native","identity":{"authority":"example","subject":"synthetic"}}}});
    ws.send(Message::Text(completion.to_string().into()))
        .await?;
    awaited(async {
        while account_request(&host, status.clone()).await.unwrap()["login_confirmed"] != true {
            clock::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert_eq!(
        account_request(&host, login).await?["login"]["state"],
        "completed"
    );
    assert_eq!(account_request(&host, brake).await?["brake_unseen"], false);
    let local = account_program(&cfg, &["status"]).await?;
    assert!(local.status.success(), "{:?}", local.stderr);
    assert_eq!(
        serde_json::from_slice::<Value>(&local.stdout)?,
        account_request(&host, status).await?
    );
    assert_eq!(account_request(&host, back).await?["owner"], "old");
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
    host.stop().await
}

#[tasks::test]
#[ignore = "requires the staged session Pack"]
async fn floor_kind_holds_unclaimed_start_and_explains_why() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = prepare_for(root.path(), "codex")?;
    let host = Process::start(&path).await?;
    let (key, encryption) = enroll(&host, root.path()).await?;
    api(&host,&json!({"tag":"create","session":"n-a","operation":"first","provider":"codex","first":"waiting"})).await?;
    host.stop().await?;
    // The digest can impose a floor even when the launch name is generic.
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let digest = cfg["plugins"][1]["digest"].as_str().unwrap().to_owned();
    cfg["provider_kinds"] = json!({(digest):"antigravity"});
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    ws.send(Message::Text(machine_link::FLOOR_PREFIX.into()))
        .await?;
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
    let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
    assert_eq!(page["summary"]["start"]["tag"], "held", "{page}");
    assert_eq!(
        page["summary"]["start"]["reason"],
        "Missing or invalid Machine floor policy"
    );
    assert_eq!(page["items"][0]["text"], "waiting");
    assert_eq!(page["items"][0]["state"]["tag"], "held");
    host.stop().await?;
    Ok(())
}

#[path = "automations.rs"]
mod automations;
#[path = "projects.rs"]
mod projects;

#[path = "checkout.rs"]
mod checkout;
#[path = "files.rs"]
mod files;

#[path = "image_isolation.rs"]
mod image_isolation;
#[path = "trusted.rs"]
mod trusted;
#[path = "waits.rs"]
mod waits;

#[tasks::test]
#[ignore = "staged Pack"]
async fn r8_off_and_person_only() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir()?;
    let file = prepare(root.path())?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let host = Process::start(&file).await?;
    assert_eq!(host.request("/v1/push", None, &headers).await?.0, 404);
    host.stop().await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&file)?)?;
    let key = root.path().join("private");
    fs::write(&key, [9; 32])?;
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600))?;
    cfg["push"] = json!({"private_key_file":key,"subject":"mailto:test@example.invalid","origins":["https://push.invalid"]});
    cfg["settings_sign_out_all"] = json!(true);
    fs::write(&file, cfg.to_string())?;
    let host = Process::start(&file).await?;
    let (status, body) = host.request("/v1/push", None, &headers).await?;
    assert_eq!(status, 200);
    let public = serde_json::from_str::<Value>(&body)?["public_key"].clone();
    let q=json!({"tag":"subscribe","operation":"sub","endpoint":"https://push.invalid/device","keys":{"p256dh":public,"auth":"AAAAAAAAAAAAAAAAAAAAAA"}}).to_string();
    let token = admin(&file, "issue", "session", "n-test").await?;
    let agent = format!("Authorization: Bearer {token}\r\n");
    assert_eq!(host.request("/v1/push", Some(&q), &agent).await?.0, 403);
    assert_eq!(host.request("/v1/push", Some(&q), "").await?.0, 401);
    let read = json!({"tag":"chosen","endpoint":"https://push.invalid/device"}).to_string();
    assert_eq!(
        host.request("/v1/push", Some(&read), &headers).await?.0,
        404
    );
    for _ in 0..2 {
        let (status, body) = host.request("/v1/push", Some(&q), &headers).await?;
        assert_eq!(status, 200, "{body}");
        assert_eq!(
            serde_json::from_str::<Value>(&body)?,
            json!({"tag":"stored","operation":"sub"})
        );
    }
    let rm = json!({"tag":"remove","operation":"rm","endpoint":"https://push.invalid/device"})
        .to_string();
    assert_eq!(host.request("/v1/push", Some(&rm), &headers).await?.0, 200);
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn uploads_and_push_are_independent() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir()?;
    let file = prepare(root.path())?;
    let base: Value = serde_json::from_slice(&fs::read(&file)?)?;
    let key = root.path().join("private");
    fs::write(&key, [9; 32])?;
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600))?;
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    for (uploads, push) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut cfg = base.clone();
        if uploads {
            cfg["uploads"] = json!(true);
        }
        if push {
            cfg["push"] = json!({"private_key_file":key,"subject":"mailto:test@example.invalid","origins":["https://push.invalid"]});
        }
        fs::write(&file, cfg.to_string())?;
        let host = Process::start(&file).await?;
        assert_eq!(
            host.request("/v1/push", None, &headers).await?.0,
            if push { 200 } else { 404 }
        );
        let (code, choices) = host.request("/v1/projects", None, &headers).await?;
        assert_eq!(code, 200);
        let list: Value = serde_json::from_str(&choices)?;
        assert_eq!(list.get("uploads"), uploads.then_some(&Value::Bool(true)));
        assert!(list.get("session_options").is_none());
        let session = format!("n-{uploads}-{push}");
        let text = "x".repeat(8193);
        let create = json!({"tag":"create","session":session,"operation":session,"provider":"codex","first":text});
        let (status, _) = host
            .request(service::PATH, Some(&create.to_string()), &headers)
            .await?;
        if uploads {
            assert_eq!(status, 200);
            let page = api(&host, &json!({"tag":"history","session":session})).await?;
            assert_eq!(
                page["items"][0]["text"].as_str().map(str::len),
                Some(text.len())
            );
        } else {
            assert!((400..500).contains(&status), "{status}");
        }
        host.stop().await?;
    }
    Ok(())
}
#[path = "slow.rs"]
mod slow;

#[path = "browser.rs"]
mod browser;
#[path = "gui_guest.rs"]
mod gui_guest;
#[path = "node_reads.rs"]
mod node_reads;
#[path = "slow_guest.rs"]
mod slow_guest;
#[path = "translation.rs"]
mod translation;

#[tasks::test]
#[ignore = "staged Pack"]
async fn operational_settings_require_an_offer_and_a_person() -> Result<()> {
    let root = tempfile::tempdir()?;
    let file = prepare(root.path())?;
    let browser = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let names = [
        "security",
        "observability",
        "maintenance",
        "upgrades",
        "evals",
        "experiments",
    ];
    let mut cfg: Value = serde_json::from_slice(&fs::read(&file)?)?;
    let host = Process::start(&file).await?;
    for name in names {
        let path = format!("/v1/settings/{name}");
        assert_eq!(host.request(&path, None, &browser).await?.0, 404);
        cfg[format!("settings_{name}")] = json!(true);
    }
    assert_eq!(host.request("/version", None, &browser).await?.0, 404);
    cfg["settings_about"] = json!(true);
    let end = "/auth/sign-out-all";
    assert_eq!(host.request(end, Some(""), &browser).await?.0, 404);
    host.stop().await?;
    cfg["settings_sign_out_all"] = json!(true);
    fs::write(&file, cfg.to_string())?;
    let host = Process::start(&file).await?;
    let token = admin(&file, "issue", "session", "n-test").await?;
    let agent = format!("Authorization: Bearer {token}\r\n");
    for name in names {
        let path = format!("/v1/settings/{name}");
        assert_eq!(host.request(&path, None, &agent).await?.0, 403);
        assert_eq!(host.request(&path, None, &browser).await?.0, 200);
    }
    assert_eq!(host.request("/version", None, &agent).await?.0, 403);
    let (code, version) = host.request("/version", None, &browser).await?;
    assert_eq!(code, 200);
    let mut digest = Sha256::new();
    // In simulated time the service is a part of this program.
    let program = if stand::simulated() {
        std::env::current_exe()?
    } else {
        BIN.into()
    };
    std::io::copy(&mut fs::File::open(program)?, &mut digest)?;
    assert_eq!(
        serde_json::from_str::<Value>(&version)?["version"],
        format!("{} {:x}", env!("CARGO_PKG_VERSION"), digest.finalize())
    );
    for action in ["pause", "fence"] {
        let path = format!("/v1/settings/experiments/missing/{action}");
        assert_eq!(host.request(&path, Some("{}"), &browser).await?.0, 409);
    }
    assert_eq!(host.request(end, Some(""), &agent).await?.0, 403);
    assert_eq!(host.request(end, Some(""), &browser).await?.0, 428);
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn extension_management_is_dark_without_signed_host_pins() -> Result<()> {
    let root = tempfile::tempdir()?;
    let file = prepare(root.path())?;
    let host = Process::start(&file).await?;
    let browser = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    assert_eq!(
        host.request("/v1/extension-management", None, &browser)
            .await?
            .0,
        404
    );
    assert_eq!(
        host.request(
            "/v1/extension-management/demo/tools/install",
            Some("{}"),
            &browser
        )
        .await?
        .0,
        404
    );
    host.stop().await
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn session_login_checks_requester_and_release_across_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfgp = setup_account(root.path(), "codex", false)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&cfgp)?)?;
    for f in ["settings_providers", "settings_login", "session_login"] {
        cfg[f] = json!(true);
    }
    fs::write(&cfgp, cfg.to_string())?;
    let mut host = Process::start(&cfgp).await?;
    let (key, encryption) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    account_request(
        &host,
        json!({"tag":"open","number":1,"approval":"own login"}),
    )
    .await?;
    let version = cfg["account"]["provider_version"].clone();
    let digest = cfg["account"]["provider_generation_digest"]
        .as_str()
        .unwrap()
        .to_owned();
    let scope = cfg["scope"].as_str().unwrap().to_owned();
    let inventory = json!({"type":"event","event":{"event":"plugin_inventory","observed_at_ms":1,"plugins":[{
        "plugin_id":"codex","plugin_version":version,"plugin_kind":"agent_provider","generation_digest":digest,
        "contract_fingerprint":"contract","state":"active","active_session_leases":0,"replica_state":"absent","materialization_state":"not_installed"}]}});
    ws.send(Message::Text(inventory.to_string().into())).await?;
    let path = format!("/v1/account/{scope}");
    let me = |t: &str| format!("Origin: https://{NAME}\r\nCookie: __Host-session={t}\r\n");
    let bound = |who: &str, sc: &str, d: &str, snap: bool| {
        format!(
            "{who}x-matrix-account: {sc}\r\nx-matrix-provider-digest: {d}\r\n{}",
            if snap {
                "x-matrix-login-snapshot: 1\r\n"
            } else {
                ""
            }
        )
    };
    let begin = json!({"tag":"begin_login","operation":"first"}).to_string();
    let who = me("synthetic");
    let token = admin(&cfgp, "issue", "session", "n-a").await?;
    for (h, why) in [
        (bound(&who, "other", &digest, false), "scope"),
        (bound(&who, &scope, "sha256:00", false), "digest"),
        (
            bound(
                &format!("Authorization: Bearer {token}\r\n"),
                &scope,
                &digest,
                false,
            ),
            "agent",
        ),
        (bound(&who, &scope, &digest, true), "snapshot begin"),
    ] {
        let r = host.request(&path, Some(&begin), &h).await?;
        ensure!(r.0 == 403, "{why}");
    }
    let out = json!({"tag":"logout","operation":"bye","generation":1}).to_string();
    assert_eq!(
        host.request(&path, Some(&out), &bound(&who, &scope, &digest, false))
            .await?
            .0,
        403
    );
    let mut r = (0, String::new());
    for _ in 0..200 {
        r = host
            .request(&path, Some(&begin), &bound(&who, &scope, &digest, false))
            .await?;
        if r.0 == 200 {
            break;
        }
        clock::sleep(Duration::from_millis(15)).await;
    }
    ensure!(r.0 == 200);
    let b = read(&mut ws).await?;
    ensure!(b["command"]["command"] == "begin_native_login", "{b}");
    // the same operation and snapshots send nothing more
    host.request(&path, Some(&begin), &bound(&who, &scope, &digest, false))
        .await?;
    for _ in 0..3 {
        let r = host
            .request(
                &path,
                Some(r#"{"tag":"login_status"}"#),
                &bound(&who, &scope, &digest, true),
            )
            .await?;
        ensure!(r.0 == 200, "{r:?}");
    }
    while let Ok(frame) = timeout(Duration::from_millis(600), read(&mut ws)).await {
        assert_ne!(frame?["command"]["command"], "begin_native_login");
    }
    host.child.kill().await?;
    host = Process::start(&cfgp).await?;
    let mut ws = online(&host, &key, &encryption).await?;
    host.request(&path, Some(&begin), &bound(&who, &scope, &digest, false))
        .await?;
    while let Ok(frame) = timeout(Duration::from_millis(800), read(&mut ws)).await {
        assert_ne!(frame?["command"]["command"], "begin_native_login");
    }
    host.child.kill().await?;
    // another person of the same service
    cfg["signin"]["owner"] = json!("second");
    fs::write(&cfgp, cfg.to_string())?;
    let expires = Time.now().day_ms / 1000 + 300;
    fs::write(
        root.path()
            .join("auth/persons")
            .join(format!("{:x}", Sha256::digest(b"second"))),
        json!({"issuer":cfg["signin"]["issuer"],"subject":"second","expires":expires}).to_string(),
    )?;
    let host = Process::start(&cfgp).await?;
    for (body, snap) in [
        (json!({"tag":"login_status"}), true),
        (json!({"tag":"login_status","request_id":"first"}), true),
        (json!({"tag":"cancel_login","request_id":"first"}), false),
        (
            json!({"tag":"submit_login_code","request_id":"first","code":"x"}),
            false,
        ),
        (json!({"tag":"begin_login","operation":"first"}), false),
    ] {
        let r = host
            .request(
                &path,
                Some(&body.to_string()),
                &bound(&me("second"), &scope, &digest, snap),
            )
            .await?;
        assert_eq!(r.0, 409, "{body}");
    }
    host.stop().await
}
