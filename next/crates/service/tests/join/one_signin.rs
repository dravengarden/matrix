//! One sign-in for two Machines, against the whole host. Every credential here
//! is synthetic.
use super::accounts::*;
use super::*;
use waits::trash::soon;

const PIN: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// Codex with the right and the pin that open the vault.
fn portable(dir: &Path) -> Result<()> {
    let edit = |name: &str, change: &dyn Fn(&mut Value)| -> Result<String> {
        let mut value: Value = serde_json::from_slice(&fs::read(dir.join(name))?)?;
        change(&mut value);
        let text = value.to_string();
        fs::write(dir.join(name), &text)?;
        Ok(format!("sha256:{:x}", Sha256::digest(text)))
    };
    let manifest = edit("manifest.json", &|v| {
        v["requested_rights"] = json!(["start_worker", "login", "service_login"]);
    })?;
    let program = edit("program.json", &|v| v["portable_fingerprint"] = json!(PIN))?;
    edit("grant", &|v| {
        v["manifest_sha256"] = json!(manifest);
        v["program_sha256"] = json!(program);
    })?;
    Ok(())
}

fn config(root: &Path) -> Result<PathBuf> {
    shared(root, pair(root, true)?)
}
pub(super) fn shared(root: &Path, path: PathBuf) -> Result<PathBuf> {
    portable(root)?;
    portable(&root.join("other"))?;
    let signer = root.join("signer");
    keypair(&signer)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let mut places = cfg["account"]["policy"]["places"].clone();
    let far = cfg["accounts"]["other"]["place"].clone();
    places.as_array_mut().unwrap().push(far.clone());
    cfg["account"]["policy"]["places"] = places;
    cfg["account"]["one_sign_in"] = json!("fixture");
    cfg["account"]["service_signer"] = json!(signer);
    let mut second = cfg["account"].clone();
    second["place"] = far;
    second["provider_directory"] = json!(root.join("other"));
    second["provider_policy"] = json!(root.join("other/grant"));
    cfg["accounts"]["other"] = second;
    cfg["account_vault"] = json!(root);
    for name in [
        "settings_agents",
        "agent_profiles",
        "settings_providers",
        "settings_login",
        "settings_capacity",
        "settings_machines",
        "settings_usage",
    ] {
        cfg[name] = json!(true);
    }
    fs::write(&path, cfg.to_string())?;
    // The native sign-in of before was of the same person.
    let db = Journal::open(&root.join("ledger"), &root.join("witness"))?;
    db.write_with(|tx| {
        let who = serde_json::to_vec(&identity("someone"))?;
        tx.execute(
            "UPDATE native_logins SET identity_hash=?",
            [format!("{:x}", Sha256::digest(who))],
        )?;
        Ok(())
    })?;
    Ok(path)
}
fn identity(subject: &str) -> machine_wire::NativeIdentity {
    serde_json::from_value(json!({"authority":"chatgpt","subject":subject,"tenant":"team"}))
        .unwrap()
}

fn release() -> (Value, String) {
    let manifest: Value =
        serde_json::from_slice(include_bytes!("../../../../plugins/codex/manifest.json")).unwrap();
    let digest = format!("sha256:{:x}", Sha256::digest(b"generation"));
    (manifest["version"].clone(), digest)
}
async fn say(ws: &mut Socket, event: Value) -> Result<()> {
    let frame = json!({"type":"event","event":event});
    ws.send(Message::Text(frame.to_string().into())).await?;
    Ok(())
}
pub(super) async fn installed(ws: &mut Socket) -> Result<()> {
    let (version, digest) = release();
    say(ws, json!({"event":"plugin_inventory","observed_at_ms":1,"plugins":[{
        "plugin_id":"codex","plugin_version":version,"plugin_kind":"agent_provider","generation_digest":digest,
        "contract_fingerprint":"contract","state":"active","active_session_leases":0,
        "replica_state":"absent","materialization_state":"not_installed"}]})).await
}
async fn asked(ws: &mut Socket, kind: &str) -> Result<Value> {
    timeout(Duration::from_secs(15), async {
        loop {
            let frame = read_any(ws).await?;
            if frame["command"]["command"] == kind {
                return Ok(frame["command"].clone());
            }
        }
    })
    .await
    .with_context(|| format!("waiting for {kind}"))?
}
fn credential(token: &str) -> Value {
    json!({"auth_json":STANDARD.encode(json!({"token":token}).to_string())})
}
/// Confirms the delivery and tells its generation.
pub(super) async fn applied(ws: &mut Socket) -> Result<u64> {
    let frame = asked(ws, "apply_provider_auth").await?;
    let generation = &frame["envelope"]["auth_generation"];
    say(ws, json!({"event":"provider_auth_receipt","request_id":frame["request_id"],"provider_id":"codex",
        "account_id":UUID,"auth_generation":generation,"replica_state":"current","materialization_state":"current"})).await?;
    generation.as_u64().context("generation")
}
pub(super) async fn sign_in(host: &Process, ws: &mut Socket, id: &str, token: &str) -> Result<()> {
    let begin = json!({"tag":"begin_login","operation":id});
    timeout(Duration::from_secs(3), async {
        while account_request(host, begin.clone()).await.is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    let frame = asked(ws, "begin_login").await?;
    let (version, digest) = release();
    say(ws, json!({"event":"service_auth_candidate","request_id":frame["request_id"],"provider_id":"codex",
        "account_id":UUID,"auth_method":"chatgpt-subscription","provider_version":version,
        "generation_digest":digest,"auth_contract_fingerprint":"native","portable_schema":"codex-auth-v1",
        "native_identity":identity("someone"),"bundle":credential(token)})).await?;
    let end = asked(ws, "finalize_provider_auth_candidate").await?;
    say(
        ws,
        json!({"event":"command_result","request_id":end["request_id"],"accepted":true}),
    )
    .await
}
pub(super) async fn placed(host: &Process, scope: &str, mut body: Value) -> Result<String> {
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let path = format!("/accounts/{scope}/v1/commands");
    let agents = page(host, "/v1/projects").await?["agent_profiles"].clone();
    body["agent"] = json!({"id":agents[0]["id"],"revision":agents[0]["revision"]});
    let (status, reply) = host
        .request(&path, Some(&body.to_string()), &headers)
        .await?;
    ensure!(status == 200, "{status} {reply}");
    Ok(reply)
}
async fn create(host: &Process, ws: &mut Socket, scope: &str, session: &str) -> Result<Value> {
    let body = json!({"tag":"create","session":session,"provider":"codex","operation":"create"});
    // Its delivery and the wake of its place travel on their own.
    let reply = placed(host, scope, body).await?;
    let start = match workers::next(ws, "ensure_session").await {
        Ok(start) => start,
        Err(error) => {
            let page = api(host, &json!({"tag":"history","session":session})).await?;
            anyhow::bail!("{error:#} {reply} {page}")
        }
    };
    assert_eq!(start["session"]["session_id"], session);
    assert_eq!(start["session"]["provider_account_id"], UUID);
    Ok(start)
}
async fn page(host: &Process, path: &str) -> Result<Value> {
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, reply) = host.request(path, None, &headers).await?;
    ensure!(status == 200, "{path} {status} {reply}");
    Ok(serde_json::from_str(&reply)?)
}
/// One account everywhere, and two Machines to start on.
async fn shown(host: &Process, ready: bool, used: [u64; 2]) -> Result<()> {
    let list = page(host, "/v1/projects").await?;
    let rows = list["accounts"].as_array().context("accounts")?;
    assert_eq!(rows.len(), 2, "{list}");
    let far = rows.iter().find(|r| r["scope"] == "other").unwrap();
    assert_eq!(
        (&far["account"], &far["ready"]),
        (&json!("fixture"), &json!(ready))
    );
    let near = rows.iter().find(|r| r["scope"] == "fixture").unwrap();
    assert!(
        near["account"].is_null() && near["ready"].is_null(),
        "{near}"
    );
    assert_eq!(
        list["agent_profiles"].as_array().unwrap().len(),
        1,
        "{list}"
    );
    for (path, kind) in [
        ("providers", "providers"),
        ("capacity", "capacity"),
        ("usage", "usage"),
    ] {
        let list = page(host, &format!("/v1/settings/{path}")).await?;
        assert_eq!(list[kind].as_array().unwrap().len(), 1, "{list}");
        assert_eq!(list[kind][0]["label"], "fixture");
        if kind == "providers" {
            assert_eq!(list[kind][0]["signed_in"], true, "{list}");
            assert_eq!(list[kind][0]["can_login"], true, "{list}");
        }
    }
    let machines = page(host, "/v1/settings/machines").await?;
    for (name, used) in ["fixture", "second"].into_iter().zip(used) {
        let rows = machines["machines"].as_array().unwrap();
        let row = rows.iter().find(|r| r["machine"] == name).unwrap();
        assert_eq!(row["used"], used, "{machines}");
    }
    Ok(())
}
async fn turn(ws: &mut Socket, session: &str, seq: u64, body: Value) -> Result<()> {
    send(ws, json!({"type":"worker_event","session_id":session,"worker_epoch":"w","runtime_seq":seq,"event":body})).await
}
async fn prompted(host: &Process, ws: &mut Socket, session: &str, text: &str) -> Result<Value> {
    api(
        host,
        &json!({"tag":"prompt","session":session,"operation":text,"text":text}),
    )
    .await?;
    let prompt = workers::next(ws, "prompt").await?;
    assert_eq!(prompt["content"][0]["text"], text);
    Ok(prompt["command_id"].clone())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn one_sign_in_serves_two_machines_and_ends_no_session() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut near = online(&host, &key, &enc).await?;
    let mut far = second_line(&host, root.path()).await?;
    installed(&mut near).await?;
    installed(&mut far).await?;

    // The native sign-in works as before, and only on its own Machine.
    let old = create(&host, &mut near, "fixture", "n-a").await?;
    assert_eq!(old["session"]["provider_auth_generation"], 1);
    send(
        &mut near,
        json!({"type":"snapshot","worker":snapshot(&old)}),
    )
    .await?;
    event(&mut near, 1, json!({"event":"ready"})).await?;
    let status = other(&host, json!({"tag":"status"})).await?;
    assert_eq!(status["login_confirmed"], false);

    shown(&host, false, [1, 0]).await?;

    sign_in(&host, &mut near, "all", "one").await?;
    assert_eq!(applied(&mut near).await?, 2);
    assert_eq!(applied(&mut far).await?, 2);
    let there = create(&host, &mut far, "other", "n-far").await?;
    assert_eq!(there["session"]["provider_auth_generation"], 2);
    assert_eq!(there["session"]["cwd"], "/");
    let here = create(&host, &mut near, "fixture", "n-new").await?;
    assert_eq!(here["session"]["provider_auth_generation"], 2);
    shown(&host, true, [2, 1]).await?;

    // What ran with the native sign-in goes on. A refused credential stops it
    // alone, and says how to go on.
    let id = prompted(&host, &mut near, "n-a", "before").await?;
    event(
        &mut near,
        2,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
    .await?;
    event(
        &mut near,
        3,
        json!({"event":"turn_ended","turn_id":id,
        "stop_reason":r#"error: Internal error: {"codexErrorInfo":"unauthorized"}"#}),
    )
    .await?;
    let history = json!({"tag":"history","session":"n-a"});
    timeout(Duration::from_secs(4), async {
        loop {
            let page = api(&host, &history).await?;
            if let Some(reason) = page["summary"]["issue"]["reason"].as_str() {
                assert!(
                    reason.contains("refused the sign-in of this session"),
                    "{page}"
                );
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await??;
    let status = account_request(&host, json!({"tag":"status"})).await?;
    assert_eq!(status["holds"], json!([]));
    assert_eq!(status["login_confirmed"], true);
    let snap = snapshot(&here);
    send(&mut near, json!({"type":"snapshot","worker":snap})).await?;
    turn(&mut near, "n-new", 1, json!({"event":"ready"})).await?;
    let id = prompted(&host, &mut near, "n-new", "still").await?;
    let began = json!({"event":"turn_started","turn_id":id,"command_id":id});
    turn(&mut near, "n-new", 2, began).await?;

    // The far Machine refreshes. The near one gets it, and so does a line that
    // was not there, after a restart of the service.
    let (version, digest) = release();
    say(&mut far, json!({"event":"provider_auth_refresh_candidate","request_id":"r","provider_id":"codex",
        "account_id":UUID,"expected_generation":2,"provider_version":version,"generation_digest":digest,
        "auth_contract_fingerprint":"native","portable_schema":"codex-auth-v1","auth_method":"chatgpt",
        "native_identity":identity("someone"),"bundle":credential("two")})).await?;
    assert_eq!(applied(&mut far).await?, 3);
    asked(&mut near, "apply_provider_auth").await?;
    drop(near);
    host.stop().await?;
    let host = Process::start(&path).await?;
    let mut near = online(&host, &key, &enc).await?;
    installed(&mut near).await?;
    assert_eq!(applied(&mut near).await?, 3);
    let status = account_request(&host, json!({"tag":"status"})).await?;
    assert_eq!(status["login_confirmed"], true);
    assert_eq!(status["holds"], json!([]));

    let vault = root.path().join("account-vault/accounts").join(UUID);
    let refused: Value = serde_json::from_slice(&fs::read(vault.join("refused.json"))?)?;
    assert!(refused.to_string().contains("\"sessions\":1"), "{refused}");
    host.stop().await
}

/// The laptop sleeps through a sign-in and a restart. Nobody waits for it, and
/// the message sent meanwhile reaches its worker once.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_sleeping_laptop_holds_up_nobody_and_gets_its_message_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut near = online(&host, &key, &enc).await?;
    let mut laptop = second_line(&host, root.path()).await?;
    installed(&mut near).await?;
    installed(&mut laptop).await?;
    sign_in(&host, &mut near, "all", "one").await?;
    let first = applied(&mut near).await?;
    assert_eq!(applied(&mut laptop).await?, first);
    let start = create(&host, &mut laptop, "other", "n-far").await?;
    let worker = snapshot(&start);
    send(&mut laptop, json!({"type":"snapshot","worker":worker})).await?;
    turn(&mut laptop, "n-far", 1, json!({"event":"ready"})).await?;

    // The lid closes. The message waits; everything else goes on.
    drop(laptop);
    timeout(Duration::from_secs(3), async {
        while host.health().await.unwrap()["machine_away_since_ms"]["second"].is_null() {
            tokio::time::sleep(Duration::from_millis(10)).await
        }
    })
    .await?;
    let ask = json!({"tag":"prompt","session":"n-far","operation":"late","text":"late"});
    soon(&host, &ask).await?;
    sign_in(&host, &mut near, "more", "two").await?;
    let second = applied(&mut near).await?;
    assert!(second > first);
    let here = create(&host, &mut near, "fixture", "n-new").await?;
    assert_eq!(here["session"]["provider_auth_generation"], second);
    drop(near);
    host.stop().await?;
    let host = Process::start(&path).await?;
    let mut near = online(&host, &key, &enc).await?;
    installed(&mut near).await?;
    create(&host, &mut near, "fixture", "n-next").await?;

    // It wakes with the same worker, takes the new credential and answers.
    let mut laptop = second_again(&host, root.path()).await?;
    installed(&mut laptop).await?;
    send(&mut laptop, json!({"type":"snapshot","worker":worker})).await?;
    let (mut delivered, mut renewed) = (Vec::new(), None);
    let until = tokio::time::Instant::now() + Duration::from_secs(8);
    while let Ok(Ok(frame)) = tokio::time::timeout_at(until, read_any(&mut laptop)).await {
        if frame["command"]["command"] == "apply_provider_auth" {
            let generation = &frame["command"]["envelope"]["auth_generation"];
            renewed = generation.as_u64();
            say(
                &mut laptop,
                json!({"event":"provider_auth_receipt","request_id":frame["command"]["request_id"],
                "provider_id":"codex","account_id":UUID,"auth_generation":generation,
                "replica_state":"current","materialization_state":"current"}),
            )
            .await?;
        }
        let command = &frame["frame"]["command"];
        if command["command"] == "prompt" {
            assert_eq!(command["content"][0]["text"], "late");
            delivered.push(command["command_id"].clone());
            // The line is lost again before the service hears of the turn.
            if delivered.len() == 1 {
                drop(laptop);
                laptop = second_again(&host, root.path()).await?;
                installed(&mut laptop).await?;
                let mut busy = worker.clone();
                busy["state"] = json!("busy");
                busy["current_turn_id"] = command["turn_id"].clone();
                busy["last_runtime_seq"] = json!(2);
                send(&mut laptop, json!({"type":"snapshot","worker":busy})).await?;
                let began = json!({"event":"turn_started","turn_id":command["turn_id"],
                    "command_id":command["command_id"]});
                turn(&mut laptop, "n-far", 2, began).await?;
            }
        }
    }
    assert_eq!(renewed, Some(second));
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    host.stop().await
}

async fn row(host: &Process) -> Result<Value> {
    let list = page(host, "/v1/settings/providers").await?;
    Ok(list["providers"][0].clone())
}
/// These Machines did not confirm the end of the sign-in.
async fn waits(host: &Process, names: Value) -> Result<()> {
    let mut last = Value::Null;
    for _ in 0..200 {
        last = row(host).await?;
        if last["sign_out"]["waiting"] == names {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    anyhow::bail!("expected {names}: {last}")
}

/// The person ends the sign-in while a Machine is away, and that Machine loses
/// its place in the settings. It is named until it comes back and confirms.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_sign_out_reaches_a_machine_without_a_place() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut near = online(&host, &key, &enc).await?;
    let mut far = second_line(&host, root.path()).await?;
    installed(&mut near).await?;
    installed(&mut far).await?;
    sign_in(&host, &mut near, "all", "one").await?;
    applied(&mut near).await?;
    applied(&mut far).await?;
    create(&host, &mut far, "other", "n-far").await?;
    drop(far);
    let near_start = create(&host, &mut near, "fixture", "n-near").await?;
    let mut refused = snapshot(&near_start);
    send(&mut near, json!({"type":"snapshot","worker":refused})).await?;

    let before = row(&host).await?;
    assert_eq!(before["can_logout"], true, "{before}");
    assert_eq!(before["sign_out"], json!({}), "{before}");
    let out = json!({"tag":"logout","operation":"out","generation":before["generation"]});
    let person = format!(
        "Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nx-matrix-account: fixture\r\n"
    );
    let (status, seen) = host
        .request("/v1/account", Some(&out.to_string()), &person)
        .await?;
    assert_eq!(status, 200, "{seen}");
    waits(&host, json!(["fixture", "second"])).await?;
    let frame = asked(&mut near, "apply_provider_auth").await?;
    assert_eq!(frame["envelope"]["action"], "wipe");
    let gone = |frame: &Value| {
        json!({"event":"provider_auth_receipt","request_id":frame["request_id"],
        "provider_id":"codex","account_id":UUID,"auth_generation":frame["envelope"]["auth_generation"],
        "replica_state":"current","materialization_state":"not_installed"})
    };
    // A session that still ran is refused. That is about this session alone.
    refused["state"] = json!("crashed");
    refused["exit_detail"] = json!(r#"Internal error: {"codexErrorInfo":"unauthorized"}"#);
    send(&mut near, json!({"type":"snapshot","worker":refused})).await?;
    say(&mut near, gone(&frame)).await?;
    waits(&host, json!(["second"])).await?;
    let after = row(&host).await?;
    assert_eq!(
        (
            &after["can_logout"],
            &after["signed_in"],
            &after["can_login"]
        ),
        (&json!(false), &json!(false), &json!(true)),
        "{after}"
    );
    assert_eq!(after["holds"], json!([]), "{after}");
    drop(near);
    host.stop().await?;

    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["accounts"].as_object_mut().unwrap().remove("other");
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let mut near = online(&host, &key, &enc).await?;
    installed(&mut near).await?;
    waits(&host, json!(["second"])).await?;
    let mut far = second_again(&host, root.path()).await?;
    let frame = asked(&mut far, "apply_provider_auth").await?;
    assert_eq!(frame["envelope"]["action"], "wipe");
    say(&mut far, gone(&frame)).await?;
    waits(&host, json!([])).await?;
    host.stop().await
}

/// Its Machine replaces a worker because of another credential.
fn replaced(old: &Value, epoch: &str) -> Value {
    let mut w = snapshot(old);
    w["worker_epoch"] = json!(epoch);
    w["last_runtime_seq"] = json!(0);
    w["launch"]["agent_session_id"] = json!("thread");
    w["agent_session_id"] = json!("thread");
    w
}
/// The replacement goes to sleep before the session starts again.
async fn asleep(ws: &mut Socket, w: &Value) -> Result<()> {
    let epoch = w["worker_epoch"].as_str().unwrap();
    let ask = workers::next(ws, "hibernate_session")
        .await
        .context("replacement asked to sleep")?;
    assert_eq!(ask["command_id"], format!("roll:{epoch}"));
    assert_eq!(ask["expected_worker_epoch"], epoch);
    let session = &w["session_id"];
    send(ws, json!({"type":"command_ack","session_id":session,"command_id":ask["command_id"],"accepted":true})).await?;
    let mut gone = w.clone();
    gone["state"] = json!("exited");
    gone["exit_detail"] = json!("hibernated");
    send(ws, json!({"type":"snapshot","worker":gone})).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_worker_its_machine_replaced_sleeps_and_the_session_goes_on() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut near = online(&host, &key, &enc).await?;
    let mut far = second_line(&host, root.path()).await?;
    installed(&mut near).await?;
    installed(&mut far).await?;
    sign_in(&host, &mut near, "all", "one").await?;
    applied(&mut near).await?;
    applied(&mut far).await?;
    let start = create(&host, &mut near, "fixture", "n-a").await?;
    let old = snapshot(&start);
    send(&mut near, json!({"type":"snapshot","worker":old})).await?;
    event(&mut near, 1, json!({"event":"ready"})).await?;
    event(
        &mut near,
        2,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
    )
    .await?;
    let id = prompted(&host, &mut near, "n-a", "one").await?;
    event(
        &mut near,
        3,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
    .await?;

    // A prompt waits behind a turn. Then the worker drains, and ends with it.
    let two = json!({"tag":"prompt","session":"n-a","operation":"two","text":"two"});
    api(&host, &two).await?;
    let mut drain = old.clone();
    drain["drain_requested"] = json!(true);
    drain["state"] = json!("busy");
    drain["last_runtime_seq"] = json!(3);
    send(&mut near, json!({"type":"snapshot","worker":drain})).await?;
    event(
        &mut near,
        4,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
    )
    .await?;
    event(&mut near, 5, json!({"event":"status","state":"draining"})).await?;
    event(&mut near, 6, json!({"event":"status","state":"exited"})).await?;
    let next = replaced(&start, "x");
    send(&mut near, json!({"type":"snapshot","worker":next})).await?;
    // What it says of itself has no place in the session.
    send(&mut near, json!({"type":"worker_event","session_id":"n-a","worker_epoch":"x","runtime_seq":1,"event":{"event":"status","state":"running"}})).await?;
    asleep(&mut near, &next).await?;
    let again = workers::next(&mut near, "ensure_session")
        .await
        .context("start after the replacement")?;
    assert_eq!(again["session"]["agent_session_id"], "thread");
    let prompt = workers::ready(&mut near, &again, "y").await?;
    assert_eq!(prompt["content"][0]["text"], "two");
    let id = &prompt["command_id"];
    let say = |seq: u64, body: Value| json!({"type":"worker_event","session_id":"n-a","worker_epoch":"y","runtime_seq":seq,"event":body});
    send(
        &mut near,
        say(
            2,
            json!({"event":"turn_started","turn_id":id,"command_id":id}),
        ),
    )
    .await?;
    send(
        &mut near,
        say(
            3,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
    )
    .await?;
    timeout(Duration::from_secs(4), async {
        while !api(&host, &json!({"tag":"history","session":"n-a"})).await?["items"][1]["state"]
            .to_string()
            .contains("ended")
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;

    // The next one is replaced while the line is down.
    drop(near);
    let next = replaced(&again, "z");
    let mut near = waits::idle_recovery::line(&host, &key, &enc, vec![next.clone()]).await?;
    asleep(&mut near, &next).await?;
    let three = json!({"tag":"prompt","session":"n-a","operation":"three","text":"three"});
    api(&host, &three).await?;
    let again = workers::next(&mut near, "ensure_session")
        .await
        .context("start after the replacement")?;
    let prompt = workers::ready(&mut near, &again, "last").await?;
    assert_eq!(prompt["content"][0]["text"], "three");
    let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
    assert!(page["summary"]["issue"].is_null(), "{page}");
    host.stop().await
}

/// Its Machine ends the workers of an account while it takes a credential. A
/// prompt sent into that moment would come back unsent, for a person to decide.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_prompt_waits_while_its_machine_takes_a_credential() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut near = online(&host, &key, &enc).await?;
    installed(&mut near).await?;
    sign_in(&host, &mut near, "all", "one").await?;
    applied(&mut near).await?;
    let start = create(&host, &mut near, "fixture", "n-new").await?;
    let snap = snapshot(&start);
    send(&mut near, json!({"type":"snapshot","worker":snap})).await?;
    turn(&mut near, "n-new", 1, json!({"event":"ready"})).await?;

    // The other way round: a prompt that is on its way arrives first.
    let id = prompted(&host, &mut near, "n-new", "first").await?;
    sign_in(&host, &mut near, "more", "two").await?;
    let early = timeout(
        Duration::from_millis(1500),
        asked(&mut near, "apply_provider_auth"),
    );
    assert!(early.await.is_err(), "sent before the prompt began");
    let began = json!({"event":"turn_started","turn_id":id,"command_id":id});
    turn(&mut near, "n-new", 2, began).await?;
    let frame = asked(&mut near, "apply_provider_auth").await?;
    let ended = json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"});
    turn(&mut near, "n-new", 3, ended).await?;
    let text = json!({"tag":"prompt","session":"n-new","operation":"text","text":"text"});
    while let Err(e) = api(&host, &text).await {
        // The page repeats a busy answer with the same operation too.
        ensure!(e.to_string().contains("session busy"), "{e}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let early = timeout(
        Duration::from_millis(1500),
        workers::next(&mut near, "prompt"),
    );
    assert!(early.await.is_err(), "sent while the Machine takes it");
    say(&mut near, json!({"event":"provider_auth_receipt","request_id":frame["request_id"],"provider_id":"codex",
        "account_id":UUID,"auth_generation":frame["envelope"]["auth_generation"],"replica_state":"current",
        "materialization_state":"current"})).await?;
    // Its Machine can name the workers it ends a moment later.
    let early = timeout(
        Duration::from_millis(500),
        workers::next(&mut near, "prompt"),
    );
    assert!(early.await.is_err(), "sent right after the receipt");
    let sent = workers::next(&mut near, "prompt").await?;
    assert_eq!(sent["content"][0]["text"], "text");
    host.stop().await
}

/// The first worker of a session can meet that moment too. It ends before it
/// said that it is ready, and the message goes on with the next one.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_start_its_machine_replaced_at_once_goes_on_with_its_message() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut near = online(&host, &key, &enc).await?;
    installed(&mut near).await?;
    sign_in(&host, &mut near, "all", "one").await?;
    applied(&mut near).await?;
    let start = create(&host, &mut near, "fixture", "n-a").await?;
    api(
        &host,
        &json!({"tag":"prompt","session":"n-a","operation":"text","text":"text"}),
    )
    .await?;
    let mut born = snapshot(&start);
    born["state"] = json!("starting");
    born["drain_requested"] = json!(true);
    send(&mut near, json!({"type":"snapshot","worker":born})).await?;
    event(
        &mut near,
        1,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":false}),
    )
    .await?;
    event(&mut near, 2, json!({"event":"status","state":"draining"})).await?;
    event(&mut near, 3, json!({"event":"status","state":"exited"})).await?;
    let next = replaced(&start, "x");
    send(&mut near, json!({"type":"snapshot","worker":next})).await?;
    asleep(&mut near, &next).await?;
    let again = workers::next(&mut near, "ensure_session")
        .await
        .context("start after the replacement")?;
    let prompt = workers::ready(&mut near, &again, "y").await?;
    assert_eq!(prompt["content"][0]["text"], "text");
    host.stop().await
}

/// One worker of a session: it starts, answers one prompt and sleeps again.
pub(super) async fn lived(
    host: &Process,
    ws: &mut Socket,
    start: &Value,
    epoch: &str,
    end: &str,
) -> Result<()> {
    let session = start["session"]["session_id"].as_str().unwrap();
    let mut w = snapshot(start);
    w["worker_epoch"] = json!(epoch);
    w["generation"] = start["session"]["generation"].clone();
    send(ws, json!({"type":"snapshot","worker":w})).await?;
    let say = |seq: u64, body: Value| json!({"type":"worker_event","session_id":session,"worker_epoch":epoch,"runtime_seq":seq,"event":body});
    send(ws, say(1, json!({"event":"ready"}))).await?;
    let thread = format!("thread-{session}");
    let known = json!({"event":"agent_session_id","agent_session_id":thread,"materialized":true});
    send(ws, say(2, known)).await?;
    let text = format!("{session}-{epoch}");
    let body = json!({"tag":"prompt","session":session,"operation":text,"text":text});
    soon(host, &body).await?;
    let prompt = workers::next(ws, "prompt").await?;
    assert_eq!(prompt["content"][0]["text"], text);
    let id = &prompt["command_id"];
    let began = json!({"event":"turn_started","turn_id":id,"command_id":id});
    send(ws, say(3, began)).await?;
    let answer = json!({"sessionUpdate":"agent_message_chunk","messageId":text,"content":{"type":"text","text":text}});
    send(ws, say(4, json!({"event":"update","update":answer}))).await?;
    let ended = json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"});
    send(ws, say(5, ended)).await?;
    if end == "ended" {
        let gone = json!({"event":"status","state":"exited"});
        send(ws, say(6, gone)).await?;
    } else {
        let rest = json!({"tag":end,"session":session,"operation":format!("rest-{epoch}")});
        soon(host, &rest).await?;
        workers::next(ws, "hibernate_session").await?;
        w["exit_detail"] = json!("hibernated");
        w["state"] = json!("exited");
        w["last_runtime_seq"] = json!(5);
        w["agent_session_id"] = json!(thread);
        send(ws, json!({"type":"snapshot","worker":w})).await?;
    }
    let mut page = Value::Null;
    for _ in 0..250 {
        page = api(host, &json!({"tag":"history","session":session})).await?;
        let row = &page["summary"];
        if row["worker"]["state"] == "ended" || row["again"] == "offered" {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    anyhow::bail!("{text} did not end: {page}")
}
/// It starts again with the number, and so in the home, that it began with.
async fn woken(
    host: &Process,
    ws: &mut Socket,
    session: &str,
    end: &str,
    number: u64,
) -> Result<Value> {
    if end == "trash" {
        let back =
            json!({"tag":"restore_shown","session":session,"operation":format!("back-{number}")});
        soon(host, &back).await?;
    }
    let again = json!({"tag":"resume","session":session,"operation":format!("again-{number}")});
    soon(host, &again).await?;
    let start = workers::next(ws, "ensure_session")
        .await
        .with_context(|| format!("{session} sleeps on"))?;
    assert_eq!(start["session"]["session_id"], session);
    assert_eq!(
        start["session"]["agent_session_id"],
        format!("thread-{session}")
    );
    Ok(start)
}

/// Whoever sleeps during a new sign-in wakes up with its own conversation.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_session_that_slept_through_a_sign_in_starts_again() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["trash"] = json!(true);
    cfg["hibernate"] = json!(true);
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut near = online(&host, &key, &enc).await?;
    installed(&mut near).await?;
    // These began with the native sign-in of this Machine.
    let ends = [("n-a", "ended"), ("n-b", "hibernate"), ("n-c", "trash")];
    for (session, end) in ends {
        let start = create(&host, &mut near, "fixture", session).await?;
        assert_eq!(start["session"]["provider_auth_generation"], 1);
        lived(&host, &mut near, &start, "one", end).await?;
    }
    sign_in(&host, &mut near, "all", "one").await?;
    assert_eq!(applied(&mut near).await?, 2);
    for (session, end) in ends {
        let start = woken(&host, &mut near, session, end, 1).await?;
        assert_eq!(start["session"]["provider_auth_generation"], 1, "{session}");
        lived(&host, &mut near, &start, "two", end).await?;
    }
    let start = create(&host, &mut near, "fixture", "n-new").await?;
    assert_eq!(start["session"]["provider_auth_generation"], 2);
    lived(&host, &mut near, &start, "one", "hibernate").await?;

    // The person signs in once more.
    sign_in(&host, &mut near, "more", "two").await?;
    let last = applied(&mut near).await?;
    assert!(last > 2);
    for (session, end) in ends.into_iter().chain([("n-new", "hibernate")]) {
        let number = if session == "n-new" { 2 } else { 1 };
        let start = woken(&host, &mut near, session, end, 2).await?;
        assert_eq!(
            start["session"]["provider_auth_generation"], number,
            "{session}"
        );
        lived(&host, &mut near, &start, "three", "ended").await?;
    }
    let start = create(&host, &mut near, "fixture", "n-last").await?;
    assert_eq!(start["session"]["provider_auth_generation"], last);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn named_codex_blocks_go_only_to_the_selected_replica() -> Result<()> {
    block_case(true, false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn named_codex_blocks_refuse_legacy_collector() -> Result<()> {
    block_case(false, false).await
}

#[test]
#[ignore = "staged Pack"]
fn named_codex_blocks_need_a_fixed_machine() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["translation_blocks"] = json!({"account_id":UUID,"machine_id":"second"});
    fs::write(&path, cfg.to_string())?;
    service::host::Config::check(&path)?;
    cfg["translation_blocks"] = json!({"account_id":UUID});
    fs::write(&path, cfg.to_string())?;
    assert!(service::host::Config::check(&path).is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn named_codex_blocks_rate_limit_holds_the_account() -> Result<()> {
    block_case(true, true).await
}

async fn block_case(safe: bool, limited: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["translation_blocks"] = json!({"account_id":UUID,"machine_id":"second"});
    fs::write(&path, cfg.to_string())?;
    for dir in [root.path().to_owned(), root.path().join("other")] {
        let mut release: Value = serde_json::from_slice(&fs::read(dir.join("release.json"))?)?;
        let r = &mut release["release"];
        let mut declaration = json!({"schema":1,"token_refresh":"request","token_refresh_guard":"refresh_endpoint_refused","translation":"ephemeral_turn"});
        if safe {
            declaration["translation_isolation"] = json!("codex_cage_v1");
        }
        let bundle = serde_json::to_vec(
            &json!({"schema":"dravengarden.cowboy.plugin-hostbundle/v1","plugin_id":"codex","plugin_version":r["plugin_version"],"package_digest":r["package_digest"],"files":{"collector/portable-account.json":declaration.to_string()}}),
        )?;
        r["host_bundle_digest"] = json!(format!("sha256:{:x}", Sha256::digest(&bundle)));
        release["host_bundle_base64"] = json!(STANDARD.encode(bundle));
        let bytes = serde_json::to_vec(&release)?;
        fs::write(dir.join("release.json"), &bytes)?;
        let mut grant: Value = serde_json::from_slice(&fs::read(dir.join("grant"))?)?;
        grant["release_sha256"] = json!(format!("sha256:{:x}", Sha256::digest(&bytes)));
        fs::write(dir.join("grant"), grant.to_string())?;
    }
    let host = Process::start(&path).await?;
    let mut view = page(&host, "/v1/settings/translation-blocks").await?;
    assert_eq!(view["account_id"], UUID);
    assert_eq!(view["values"]["enabled"], false);
    host.stop().await?;
    // Simulate an already approved setting. HTTP proof checks are covered separately.
    view["values"]["enabled"] = json!(true);
    let db = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
    db.write_with(|tx| {
        tx.execute(
            "INSERT INTO reader_settings VALUES(?,1,?)",
            (
                view["dataset"].as_str().unwrap(),
                serde_json::to_vec(&view["values"])?,
            ),
        )?;
        Ok(())
    })?;
    drop(db);
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut near = online(&host, &key, &enc).await?;
    let mut far = second_line(&host, root.path()).await?;
    installed(&mut near).await?;
    installed(&mut far).await?;
    create(&host, &mut near, "fixture", "n-source").await?;
    sign_in(&host, &mut near, "all", "one").await?;
    applied(&mut near).await?;
    let generation = applied(&mut far).await?;
    timeout(Duration::from_secs(5), async {
        loop {
            let list = page(&host, "/v1/projects").await?;
            if list["accounts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["scope"] == "other" && r["ready"] == true)
            {
                return Ok::<(), anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await??;
    let body=json!({"target_lang":"zh-CN","blocks":[{"id":"b1","sessions":["n-source"],"block_hash":format!("{:x}",Sha256::digest(b"Example")),"en_markdown":"Example"}]}).to_string();
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let ask = || host.request("/v1/translation/blocks", Some(&body), &headers);
    if !safe {
        let (status, text) = timeout(Duration::from_secs(4), ask()).await??;
        assert_eq!(status, 200);
        assert!(
            text.contains("portable_translation_unsupported")
                || text.contains("machine_update_required"),
            "{text}"
        );
        host.stop().await?;
        return Ok(());
    }
    if limited {
        let refuse = async {
            let c = asked(&mut far, "translate_portable_blocks").await?;
            say(
                &mut far,
                json!({"event":"plugin_host_response","request_id":c["request_id"],
                "accepted":false,"started":true,"detail":"portable_usage_throttled"}),
            )
            .await
        };
        let ((status, text), ()) = tokio::try_join!(ask(), refuse)?;
        assert_eq!(status, 200);
        assert!(text.contains("rate limiting"), "{text}");
        assert_eq!(wait_holds(&host).await?.len(), 1);
        host.stop().await?;
        return Ok(());
    }
    let answer = async {
        let c = asked(&mut far, "translate_portable_blocks").await?;
        assert_eq!(c["request"]["account_id"], UUID);
        assert_eq!(c["request"]["auth_generation"], generation);
        assert_eq!(c["request"]["blocks"][0]["en_markdown"], "Example");
        say(&mut far,json!({"event":"plugin_host_response","request_id":c["request_id"],"accepted":true,"started":true,"payload":{"translations":{"b1":"示例"},"tokens_used":9}})).await
    };
    let check = async {
        let pair = ask().await?;
        ensure!(
            pair.0 == 200
                && serde_json::from_str::<Value>(&pair.1)?["results"][0]["translated_md"] == "示例",
            "response: {pair:?}"
        );
        Ok::<_, anyhow::Error>(pair)
    };
    let ((status, text), ()) = tokio::try_join!(check, answer)?;
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&text)?["results"][0]["translated_md"],
        "示例"
    );
    assert_eq!(
        page(&host, "/v1/settings/translation-blocks").await?["daily_tokens_used"],
        9
    );
    // A refusal on the first Machine holds the account on the second too.
    send(&mut near,json!({"type":"command_ack","session_id":"n-source","command_id":"ensure:n-source","accepted":false,
        "reason":r#"Internal error: {"codexErrorInfo":"usageLimitExceeded"}"#})).await?;
    wait_holds(&host).await?;
    let held = body.replace("Example", "Next").replace(
        &format!("{:x}", Sha256::digest(b"Example")),
        &format!("{:x}", Sha256::digest(b"Next")),
    );
    let (status, text) = timeout(
        Duration::from_secs(4),
        host.request("/v1/translation/blocks", Some(&held), &headers),
    )
    .await??;
    assert_eq!(status, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&text)?["degraded_reason"],
        "account_unavailable"
    );
    let cached = ask().await?;
    assert_eq!(
        serde_json::from_str::<Value>(&cached.1)?["results"][0]["translated_md"],
        "示例"
    );
    host.stop().await
}

/// The shared sign-in ends no native one, the earlier ones included.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_session_of_an_earlier_native_sign_in_goes_on() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["hibernate"] = json!(true);
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut near = online(&host, &key, &enc).await?;
    installed(&mut near).await?;
    let start = create(&host, &mut near, "fixture", "n-a").await?;
    assert_eq!(start["session"]["provider_auth_generation"], 1);
    lived(&host, &mut near, &start, "one", "hibernate").await?;
    drop(near);
    host.stop().await?;

    // The person signed in on this Machine once more.
    let db = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
    db.write_with(|tx| {
        tx.execute(
            "INSERT INTO native_logins SELECT scope,'newer',2,binding,who,created,state,identity_hash
             FROM native_logins WHERE request='login'",
            [],
        )?;
        Ok(())
    })?;
    let login = Login {
        machine: "fixture".into(),
        generation: 2,
    };
    let auth = Authority::new(db, Time);
    auth.open("fixture", policy(), &[], None).unwrap();
    auth.logged_in("fixture", login).unwrap();
    auth.close().unwrap();
    drop(auth);
    let host = Process::start(&path).await?;
    let mut near = online(&host, &key, &enc).await?;
    installed(&mut near).await?;
    sign_in(&host, &mut near, "all", "one").await?;
    assert_eq!(applied(&mut near).await?, 3);
    let start = woken(&host, &mut near, "n-a", "hibernate", 1).await?;
    assert_eq!(start["session"]["provider_auth_generation"], 1);
    lived(&host, &mut near, &start, "two", "ended").await?;
    host.stop().await
}

/// Another Machine refreshed the credential. This one replaces its workers
/// when they are idle. Until then a running turn keeps its tools, and the
/// person can still answer, add to and stop it. A sign-out ends that at once.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_refresh_leaves_a_running_turn_its_tools_and_controls() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["agent_calls"] = json!({"mode":"tasks"});
    for flag in ["steer", "delivery_steer"] {
        cfg[flag] = json!(true);
    }
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut near = online(&host, &key, &enc).await?;
    installed(&mut near).await?;
    sign_in(&host, &mut near, "all", "one").await?;
    applied(&mut near).await?;
    let body = json!({"tag":"create","session":"n-a","provider":"codex","operation":"create"});
    placed(&host, "fixture", body).await?;
    let grant = projects::gateway::grant(&mut near).await?;
    let start = workers::next(&mut near, "ensure_session").await?;
    let mut worker = snapshot(&start);
    worker["delivery_controls"]["version"] = json!(2);
    send(&mut near, json!({"type":"snapshot","worker":worker})).await?;
    event(&mut near, 1, json!({"event":"ready"})).await?;
    let id = prompted(&host, &mut near, "n-a", "one").await?;
    let began = json!({"event":"turn_started","turn_id":id,"command_id":id});
    event(&mut near, 2, began).await?;
    let question = include_str!("../../../machine-wire/tests/data/worker-events.jsonl")
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|x| x["frame"]["event"]["event"] == "permission_request")
        .context("question")?;
    event(&mut near, 3, question["frame"]["event"].clone()).await?;

    // Two refreshes in a row, while the turn is busy.
    worker["state"] = json!("busy");
    worker["current_turn_id"] = id.clone();
    worker["pending_permissions"] = json!([question["frame"]["event"]["request_id"]]);
    worker["drain_requested"] = json!(true);
    worker["last_runtime_seq"] = json!(3);
    for _ in 0..2 {
        send(&mut near, json!({"type":"snapshot","worker":worker})).await?;
    }
    let list = || projects::gateway::invoke("calls.list", json!({}));
    let answer = projects::gateway::ask(&mut near, &grant, list()).await?;
    assert_eq!(answer["value"]["calls"], json!([]), "{answer}");

    let read = json!({"tag":"history","session":"n-a"});
    let page = api_reading(&host, &read, "delivery").await?;
    let target = &page["summary"]["steer"]["target"];
    assert_eq!(target["turn_id"], id, "{page}");
    let steer = json!({"tag":"steer","session":"n-a","operation":"more","text":"more",
        "prompt":page["summary"]["steer"]["prompt"],"target":target});
    api(&host, &steer).await?;
    assert_eq!(
        workers::next(&mut near, "steer").await?["worker_epoch"],
        "w"
    );
    let ask = &page["items"][0]["state"]["approval"];
    let approve = json!({"tag":"approve","session":"n-a","operation":"yes","request":ask["request"],
        "epoch":ask["epoch"],"sequence":ask["sequence"],"option":"yes"});
    api(&host, &approve).await?;
    workers::next(&mut near, "permission").await?;

    let mut again = question["frame"]["event"].clone();
    again["request_id"] = json!("later");
    event(&mut near, 4, json!({"event":"permission_resolved","request_id":question["frame"]["event"]["request_id"],"option_id":"yes"})).await?;
    event(&mut near, 5, again).await?;
    let page = timeout(Duration::from_secs(4), async {
        loop {
            let page = api(&host, &read).await?;
            let open = &page["items"][0]["state"]["approval"];
            if !open["request"].is_null() && open["request"] != ask["request"] {
                return Ok::<_, anyhow::Error>(page);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await??;
    let second = &page["items"][0]["state"]["approval"];

    let seen = row(&host).await?;
    let out = json!({"tag":"logout","operation":"out","generation":seen["generation"]});
    let person = format!(
        "Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nx-matrix-account: fixture\r\n"
    );
    let (status, seen) = host
        .request("/v1/account", Some(&out.to_string()), &person)
        .await?;
    assert_eq!(status, 200, "{seen}");
    // Its Machine did not even confirm yet.
    let wipe = asked(&mut near, "apply_provider_auth").await?;
    assert_eq!(wipe["envelope"]["action"], "wipe");
    let answer = projects::gateway::ask(&mut near, &grant, list()).await?;
    assert_eq!(answer["error"]["code"], "gateway_unavailable", "{answer}");
    // A page that reads again still finds the turn to stop and its question.
    let page = api(&host, &read).await?;
    let state = &page["items"][0]["state"];
    assert_eq!(state["tag"], "running", "{page}");
    assert_eq!(state["approval"]["request"], second["request"], "{page}");
    let issue = page["summary"]["issue"]["input_id"].as_str();
    assert!(issue.is_some_and(|i| i.starts_with("login:")), "{page}");
    // The open question says that its answer goes nowhere. The one that was
    // taken before the sign-out is only repeated.
    let late = json!({"tag":"approve","session":"n-a","operation":"late","request":second["request"],
        "epoch":second["epoch"],"sequence":second["sequence"],"option":"yes"});
    let error = api(&host, &late).await.unwrap_err().to_string();
    assert!(error.contains("Your answer was not sent"), "{error}");
    api(&host, &approve).await?;
    // A person can always stop it.
    api(
        &host,
        &json!({"tag":"stop","session":"n-a","operation":"stop","prompt":"one"}),
    )
    .await?;
    workers::next(&mut near, "cancel_turn").await?;
    host.stop().await
}

async fn picker(root: &Path, prior_attempt: bool) -> Result<(Process, Socket, Socket)> {
    let path = config(root)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["session_login"] = json!(true);
    if prior_attempt {
        // A failed native attempt at home was never a usable authority login.
        let db = Journal::open(&root.join("ledger"), &root.join("witness"))?;
        db.write_with(|tx| {
            assert_eq!(tx.execute("INSERT INTO native_logins SELECT scope,'earlier',9,binding,who,created,'failed',NULL FROM native_logins WHERE scope='fixture' LIMIT 1",[])?,1);
            Ok(())
        })?;
    }
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root).await?;
    let mut near = online(&host, &key, &enc).await?;
    let mut far = second_line(&host, root).await?;
    installed(&mut near).await?;
    installed(&mut far).await?;
    let headers = format!(
        "Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nx-matrix-login-places: 1\r\n"
    );
    timeout(Duration::from_secs(5), async {
        loop {
            let (_, body) = host
                .request("/v1/settings/providers", None, &headers)
                .await?;
            let rows: Value = serde_json::from_str(&body)?;
            if rows["providers"]
                .as_array()
                .is_some_and(|r| r.len() == 2 && r.iter().all(|p| p["can_login"] == true))
            {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .context("two places not offered")??;
    assert_eq!(
        page(&host, "/v1/settings/providers").await?["providers"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    Ok((host, near, far))
}

async fn pick(host: &Process, scope: &str, machine: &str, id: &str) -> Result<bool> {
    let headers = format!(
        "Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nx-matrix-account: {scope}\r\nx-matrix-provider-digest: {}\r\nx-matrix-login-machine: {machine}\r\n",
        release().1
    );
    let begin = json!({"tag":"begin_login","operation":id}).to_string();
    let (status, _) = host
        .request(&format!("/v1/account/{scope}"), Some(&begin), &headers)
        .await?;
    Ok(status == 200)
}

async fn candidate(ws: &mut Socket, who: &str, id: &str) -> Result<()> {
    let frame = asked(ws, "begin_login").await?;
    assert_eq!(frame["request_id"], id);
    answer_candidate(ws, who, id).await
}
async fn answer_candidate(ws: &mut Socket, who: &str, id: &str) -> Result<()> {
    let (version, digest) = release();
    say(ws,json!({"event":"service_auth_candidate","request_id":id,"provider_id":"codex",
        "account_id":UUID,"auth_method":"chatgpt-subscription","provider_version":version,
        "generation_digest":digest,"auth_contract_fingerprint":"native","portable_schema":"codex-auth-v1",
        "native_identity":identity(who),"bundle":credential("synthetic")})).await?;
    let end = asked(ws, "finalize_provider_auth_candidate").await?;
    say(
        ws,
        json!({"event":"command_result","request_id":end["request_id"],"accepted":true}),
    )
    .await
}

// Read the same response headers the browser uses, including a snapshot
// taken while the second delivery is still unconfirmed.
async fn confirmed_places(host: &Process, expected: &str) -> Result<()> {
    let body = r#"{"tag":"login_status","request_id":"again"}"#;
    let headers = format!(
        "Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\nx-matrix-account: fixture\r\nx-matrix-provider-digest: {}\r\nx-matrix-login-snapshot: 1\r\n",
        release().1
    );
    let request = format!(
        "POST /v1/account/fixture HTTP/1.1\r\nHost: {NAME}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    timeout(Duration::from_secs(4), async {
        loop {
            let mut stream = TcpStream::connect(host.addr).await?;
            stream.write_all(request.as_bytes()).await?;
            let mut text = String::new();
            stream.read_to_string(&mut text).await?;
            let (head, _) = text.split_once("\r\n\r\n").context("HTTP")?;
            ensure!(
                head.contains("x-matrix-login-machine: second"),
                "wrong sign-in Machine"
            );
            if head
                .lines()
                .any(|line| line == format!("x-matrix-login-confirmed: {expected}"))
            {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("confirmation missing")?
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn picker_orders_starts_rejects_other_identity_and_delivers_to_both() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut near, mut far) = picker(root.path(), false).await?;
    assert!(!pick(&host, "other", "browser", "wrong").await?);
    assert!(account_request(&host, json!({"tag":"login_status"})).await?["login"].is_null());
    let (a, b) = tokio::join!(
        pick(&host, "fixture", "fixture", "here"),
        pick(&host, "other", "second", "there")
    );
    let (a, b) = (a?, b?);
    assert_ne!(a, b);
    let (id, ws) = if a {
        ("here", &mut near)
    } else {
        ("there", &mut far)
    };
    candidate(ws, "different", id).await?;
    let read = account_request(&host, json!({"tag":"login_status","request_id":id})).await?;
    assert_eq!(read["login"]["state"], "failed", "{read}");
    assert_eq!(
        read["login"]["detail"],
        "Another ChatGPT account. Sign in with the one used before."
    );
    assert!(pick(&host, "other", "second", "again").await?);
    candidate(&mut far, "someone", "again").await?;
    let generation = applied(&mut near).await?;
    assert_eq!(generation, 3);
    confirmed_places(&host, "fixture").await?;
    assert_eq!(applied(&mut far).await?, generation);
    confirmed_places(&host, "fixture,second").await?;
    let read = account_request(&host, json!({"tag":"login_status"})).await?;
    assert_eq!(read["login"]["state"], "completed");
    assert_eq!(read["login"]["generation"], generation);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn picker_keeps_challenge_and_cancel_bound_to_the_starting_line() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, _near, mut far) = picker(root.path(), true).await?;
    assert!(pick(&host, "other", "second", "pick").await?);
    assert_eq!(
        account_request(&host, json!({"tag":"login_status"})).await?["login"]["generation"],
        10
    );
    let frame = asked(&mut far, "begin_login").await?;
    assert_eq!(frame["request_id"], "pick");
    say(&mut far,json!({"event":"login_challenge","request_id":"pick","provider":"codex","verification_url":"https://auth.openai.com/codex/device","user_code":"TEST-ONLY","input_required":false,"secret_input":false,"expires_at_ms":4102444800000_i64})).await?;
    let check = json!({"tag":"login_status","request_id":"pick"});
    timeout(Duration::from_secs(3), async {
        loop {
            if account_request(&host, check.clone()).await?["login"]["user_code"] == "TEST-ONLY" {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .context("challenge missing at primary")??;
    drop(far);
    let _again = second_again(&host, root.path()).await?;
    let read = account_request(&host, check.clone()).await?;
    assert!(read["login"]["user_code"].is_null());
    assert!(!pick(&host, "fixture", "fixture", "duplicate").await?);
    let cancel = account_request(&host, json!({"tag":"cancel_login","request_id":"pick"})).await?;
    assert_eq!(cancel["login"]["state"], "cancelled");
    assert!(pick(&host, "fixture", "fixture", "fresh").await?);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn picker_removal_ends_the_open_request_across_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["session_login"] = json!(true);
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut near = online(&host, &key, &enc).await?;
    let mut far = second_line(&host, root.path()).await?;
    installed(&mut near).await?;
    installed(&mut far).await?;
    sign_in(&host, &mut near, "initial", "one").await?;
    applied(&mut near).await?;
    applied(&mut far).await?;
    assert!(pick(&host, "other", "second", "removed").await?);
    assert_eq!(
        asked(&mut far, "begin_login").await?["request_id"],
        "removed"
    );
    drop((near, far));
    host.stop().await?;
    cfg["accounts"].as_object_mut().unwrap().remove("other");
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let mut near = online(&host, &key, &enc).await?;
    installed(&mut near).await?;
    let status =
        account_request(&host, json!({"tag":"login_status","request_id":"removed"})).await?;
    assert_eq!(status["login"]["state"], "cancelled");
    assert!(status["login"]["user_code"].is_null());
    assert!(!pick(&host, "other", "second", "absent").await?);
    assert_eq!(row(&host).await?["can_logout"], true);
    sign_in(&host, &mut near, "fresh", "two").await?;
    assert!(applied(&mut near).await? > 2);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn picker_confirms_the_sign_in_after_an_intervening_refresh() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (host, mut near, mut far) = picker(root.path(), false).await?;
    sign_in(&host, &mut near, "initial", "one").await?;
    let first = applied(&mut near).await?;
    assert_eq!(applied(&mut far).await?, first);
    assert!(pick(&host, "other", "second", "again").await?);
    assert_eq!(asked(&mut far, "begin_login").await?["request_id"], "again");
    let (version, digest) = release();
    say(&mut near,json!({"event":"provider_auth_refresh_candidate","request_id":"r","provider_id":"codex",
        "account_id":UUID,"expected_generation":first,"provider_version":version,"generation_digest":digest,
        "auth_contract_fingerprint":"native","portable_schema":"codex-auth-v1","auth_method":"chatgpt",
        "native_identity":identity("someone"),"bundle":credential("two")})).await?;
    assert_eq!(applied(&mut near).await?, first + 1);
    assert_eq!(applied(&mut far).await?, first + 1);
    answer_candidate(&mut far, "someone", "again").await?;
    assert_eq!(applied(&mut near).await?, first + 2);
    confirmed_places(&host, "fixture").await?;
    assert_eq!(applied(&mut far).await?, first + 2);
    confirmed_places(&host, "fixture,second").await?;
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn newer_credential_recovers_plain_auth_failure() -> Result<()> {
    recover_auth(false, false, Cut::None).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn newer_credential_recovers_structured_auth_failure() -> Result<()> {
    recover_auth(true, false, Cut::None).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn newer_credential_clears_only_the_old_warning_before_the_next_message() -> Result<()> {
    recover_auth(true, true, Cut::None).await
}

#[derive(Clone, Copy, PartialEq)]
enum Cut {
    None,
    Held,
    BeforeReplay,
    Confirmed,
    Missing,
    Uncommitted,
    Wrong,
    Same,
    Unclear,
    Released,
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn newer_credential_after_restart_with_stored_refusal() -> Result<()> {
    recover_auth(true, false, Cut::Held).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn newer_credential_restart_before_refusal_replay() -> Result<()> {
    recover_auth(true, false, Cut::BeforeReplay).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn newer_credential_restart_after_confirmation() -> Result<()> {
    recover_auth(false, true, Cut::Confirmed).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn newer_credential_restart_after_release_before_exit_report() -> Result<()> {
    recover_auth(true, false, Cut::Released).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn newer_credential_requires_proof_for_this_account_and_attempt() -> Result<()> {
    for cut in [
        Cut::Missing,
        Cut::Uncommitted,
        Cut::Wrong,
        Cut::Same,
        Cut::Unclear,
    ] {
        recover_auth(true, false, cut).await?;
    }
    Ok(())
}

async fn recover_auth(structured: bool, later: bool, cut: Cut) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = config(root.path())?;
    let mut host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut near = online(&host, &key, &enc).await?;
    let mut far = second_line(&host, root.path()).await?;
    installed(&mut near).await?;
    installed(&mut far).await?;
    sign_in(&host, &mut near, "all", "one").await?;
    applied(&mut near).await?;
    applied(&mut far).await?;
    let start = create(&host, &mut near, "fixture", "n-a").await?;
    let old = snapshot(&start);
    send(&mut near, json!({"type":"snapshot","worker":old})).await?;
    event(&mut near, 1, json!({"event":"ready"})).await?;
    event(
        &mut near,
        2,
        json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
    )
    .await?;
    let id = prompted(&host, &mut near, "n-a", "one").await?;
    event(
        &mut near,
        3,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
    .await?;

    let two = json!({"tag":"prompt","session":"n-a","operation":"two","text":"two"});
    if structured && !later {
        soon(&host, &two).await?;
    }
    if cut == Cut::BeforeReplay {
        assert!(waits::frames(&mut near, 350).await?.is_empty());
        host.child.kill().await?;
        host = Process::start(&path).await?;
        let mut running = old.clone();
        running["state"] = json!("busy");
        running["current_turn_id"] = id.clone();
        running["last_runtime_seq"] = json!(3);
        near = workers::inventory(&host, &key, &enc, running).await?;
        installed(&mut near).await?;
        far = second_again(&host, root.path()).await?;
        installed(&mut far).await?;
    }
    let why = if structured {
        r#"Internal error: {"codexErrorInfo":"unauthorized"}"#
    } else {
        "Authentication required"
    };
    event(
        &mut near,
        4,
        json!({"event":"turn_ended","turn_id":id,"stop_reason":format!("error: {why}")}),
    )
    .await?;
    event(
        &mut near,
        5,
        json!({"event":"status","state":"crashed","detail":why}),
    )
    .await?;
    if !structured && !later {
        soon(&host, &two).await?;
    }
    // Same credential: no release even after another input.
    assert!(waits::frames(&mut near, 350).await?.is_empty());
    let (version, digest) = release();
    say(&mut far, json!({"event":"provider_auth_refresh_candidate","request_id":"r","provider_id":"codex",
        "account_id":UUID,"expected_generation":2,"provider_version":version,"generation_digest":digest,
        "auth_contract_fingerprint":"native","portable_schema":"codex-auth-v1","auth_method":"chatgpt",
        "native_identity":identity("someone"),"bundle":credential("two")})).await?;
    assert_eq!(applied(&mut far).await?, 3);

    // Real Machines flag even a crashed worker for credential rollout.
    let mut draining = old.clone();
    draining["last_runtime_seq"] = json!(5);
    draining["state"] = json!("crashed");
    draining["drain_requested"] = json!(true);
    draining["exit_detail"] = json!(why);
    send(&mut near, json!({"type":"snapshot","worker":draining})).await?;
    let negative = matches!(
        cut,
        Cut::Missing | Cut::Uncommitted | Cut::Wrong | Cut::Same | Cut::Unclear
    );
    if cut == Cut::Held || negative {
        asked(&mut near, "apply_provider_auth").await?;
        host.child.kill().await?;
        if negative {
            let db = rusqlite::Connection::open(&host.ledger)?;
            let sql = match cut {
                Cut::Missing => "DELETE FROM service_reviews",
                Cut::Uncommitted => {
                    "UPDATE service_reviews SET input_id=replace(input_id,'codex-held:','codex-sent:')"
                }
                Cut::Wrong => r#"UPDATE service_reviews SET input_id='codex-held:["default",2]'"#,
                Cut::Same => "UPDATE service_reviews SET input_id=replace(input_id,',2]',',3]')",
                Cut::Unclear => "UPDATE service_reviews SET input_id='codex-held:unknown'",
                _ => unreachable!(),
            };
            assert_eq!(
                db.execute(&format!("{sql} WHERE input_id GLOB 'codex-held:*'"), [])?,
                1
            );
        }
        host = Process::start(&path).await?;
        near = workers::inventory(&host, &key, &enc, draining.clone()).await?;
        installed(&mut near).await?;
    }
    assert_eq!(applied(&mut near).await?, 3);
    if negative {
        assert!(waits::frames(&mut near, 1400).await?.is_empty());
        let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
        assert_eq!(page["items"][1]["state"]["tag"], "held");
        return host.stop().await;
    }
    if later {
        // A confirmed credential clears the old 401. It cannot by itself
        // start a turn, and the next message needs no manual dismissal.
        assert!(waits::frames(&mut near, 350).await?.is_empty());
        if cut == Cut::Confirmed {
            host.child.kill().await?;
            host = Process::start(&path).await?;
            near = workers::inventory(&host, &key, &enc, draining).await?;
            installed(&mut near).await?;
        }
        soon(&host, &two).await?;
    }
    let drain = workers::next(&mut near, "drain_crashed_worker").await?;
    assert_eq!(drain["worker_epoch"], "w");
    let mut gone = old;
    gone["last_runtime_seq"] = json!(5);
    gone["state"] = json!("exited");
    gone["exit_detail"] = json!("hibernated");
    if cut == Cut::Released {
        host.child.kill().await?;
        host = Process::start(&path).await?;
        near = workers::inventory(&host, &key, &enc, gone).await?;
        installed(&mut near).await?;
    } else {
        send(&mut near, json!({"type":"snapshot","worker":gone})).await?;
    }
    let next = workers::next(&mut near, "ensure_session").await?;
    assert_eq!(next["session"]["agent_session_id"], "thread");
    let prompt = workers::ready(&mut near, &next, "fresh").await?;
    assert_eq!(prompt["content"][0]["text"], "two");
    assert!(waits::frames(&mut near, 350).await?.is_empty());
    if cut == Cut::Released {
        // The release limit must survive the crash between drain and exit.
        far = second_again(&host, root.path()).await?;
        installed(&mut far).await?;
    } else if cut != Cut::None {
        return host.stop().await;
    }
    second_failure(host, near, far, next, prompt, structured, later).await
}

// A second failure must leave queued work held, even if this worker
// refreshed in the meantime. Only a new person submission can proceed.
async fn second_failure(
    host: Process,
    mut near: Socket,
    mut far: Socket,
    next: Value,
    prompt: Value,
    structured: bool,
    later: bool,
) -> Result<()> {
    let (version, digest) = release();
    let send_fresh = |seq: u64, body: Value| json!({"type":"worker_event","session_id":"n-a","worker_epoch":"fresh","runtime_seq":seq,"event":body});
    let id = &prompt["command_id"];
    send(
        &mut near,
        send_fresh(
            2,
            json!({"event":"turn_started","turn_id":id,"command_id":id}),
        ),
    )
    .await?;
    let three = json!({"tag":"prompt","session":"n-a","operation":"three","text":"three"});
    if !later {
        soon(&host, &three).await?;
    }
    if structured {
        // This time the refused worker itself rotates before failing.
        say(&mut near, json!({"event":"provider_auth_refresh_candidate","request_id":"second","provider_id":"codex",
            "account_id":UUID,"expected_generation":3,"provider_version":version,"generation_digest":digest,
            "auth_contract_fingerprint":"native","portable_schema":"codex-auth-v1","auth_method":"chatgpt",
            "native_identity":identity("someone"),"bundle":credential("three")})).await?;
        assert_eq!(applied(&mut near).await?, 4);
        assert_eq!(applied(&mut far).await?, 4);
    }
    send(&mut near,send_fresh(3,json!({"event":"turn_ended","turn_id":id,"stop_reason":"error: Authentication required"}))).await?;
    send(
        &mut near,
        send_fresh(
            4,
            json!({"event":"status","state":"crashed","detail":"Authentication required"}),
        ),
    )
    .await?;
    assert!(waits::frames(&mut near, 1250).await?.is_empty());
    if later {
        soon(&host, &three).await?;
        let drain = workers::next(&mut near, "drain_crashed_worker").await?;
        assert_eq!(drain["worker_epoch"], "fresh");
        let mut ended = snapshot(&next);
        ended["worker_epoch"] = json!("fresh");
        ended["generation"] = next["session"]["generation"].clone();
        ended["last_runtime_seq"] = json!(4);
        ended["state"] = json!("exited");
        ended["exit_detail"] = json!("hibernated");
        send(&mut near, json!({"type":"snapshot","worker":ended})).await?;
        let third = workers::next(&mut near, "ensure_session").await?;
        let prompt = workers::ready(&mut near, &third, "third").await?;
        assert_eq!(prompt["content"][0]["text"], "three");
        assert!(waits::frames(&mut near, 350).await?.is_empty());
        return host.stop().await;
    }
    let page = api(&host, &json!({"tag":"history","session":"n-a"})).await?;
    assert_eq!(page["items"][2]["state"]["tag"], "held");
    host.stop().await
}
