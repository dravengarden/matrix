use super::*;
pub(super) const SECOND: &str = "22222222-3333-4444-5555-666666666666";
const SERVICE: &str = "svc-0123456789abcdef0123456789abcdef";
pub(super) fn pair(root: &Path, separate: bool) -> Result<PathBuf> {
    // Successful routing needs two usable accounts without a Google floor.
    placements(root, separate, "codex")
}
pub(super) fn placements(root: &Path, separate: bool, provider: &str) -> Result<PathBuf> {
    let path = prepare(root)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    add_placement(root, &mut cfg, separate, provider)?;
    fs::write(&path, cfg.to_string())?;
    Ok(path)
}

fn add_placement(root: &Path, cfg: &mut Value, separate: bool, provider: &str) -> Result<()> {
    cfg["service_id"] = json!(SERVICE);
    let dir = root.join("other");
    fs::create_dir(&dir)?;
    let (version, digest) = native::named(&dir, provider)?;
    let mut a = cfg["account"].clone();
    a["provider"] = json!(provider);
    a["provider_account_id"] = json!(SECOND);
    a["provider_version"] = version;
    a["provider_generation_digest"] = json!(digest);
    a["provider_directory"] = json!(dir);
    a["provider_policy"] = json!(dir.join("grant"));
    if separate {
        a["place"]["machine"] = json!("second");
        a["policy"]["places"] = json!([a["place"]]);
        cfg["machines"]["second"] = json!(format!("{:x}", Sha256::digest(b"second-token")));
    }
    cfg["accounts"] = json!({"other":a});
    if provider == "antigravity" {
        let package = root.join("other-pack");
        fs::create_dir(&package)?;
        fs::copy(dir.join("manifest.json"), package.join("manifest.json"))?;
        let pin = Directory::read(&package)?.digest().to_owned();
        cfg["provider_kinds"][&pin] = json!("antigravity");
        cfg["plugins"].as_array_mut().unwrap().push(json!({"directory":package,"digest":pin,"effects":{"start_worker":"lookup","login":"never_repeat"}}));
    }
    Ok(())
}
pub(super) async fn other(host: &Process, cmd: Value) -> Result<Value> {
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (code, body) = host
        .request("/v1/account/other", Some(&cmd.to_string()), &headers)
        .await?;
    ensure!(code == 200, "account {code}: {body}");
    Ok(serde_json::from_str(&body)?)
}
pub(super) async fn scoped(host: &Process, uuid: &str, command: &Value) -> Result<Value> {
    let scope = if uuid == SECOND { "other" } else { "fixture" };
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let path = format!("/accounts/{scope}/v1/commands");
    let payload = command.to_string();
    let mut delays = [50, 150].into_iter();
    loop {
        let (status, body) = host.request(&path, Some(&payload), &headers).await?;
        if status == 409
            && command["tag"] == "prompt"
            && let Ok(problem) = serde_json::from_str::<service::generated::Problem>(&body)
            && problem.field == "operation"
            && problem.value.is_empty()
            && problem.rule == "not accepted: session busy, retry with the same operation ID"
            && let Some(delay) = delays.next()
        {
            tokio::time::sleep(Duration::from_millis(delay)).await;
            continue;
        }
        ensure!(status == 200, "{status} {body}");
        return Ok(serde_json::from_str(&body)?);
    }
}
pub(super) async fn start(
    host: &Process,
    ws: &mut Socket,
    s: &str,
    scoped_create: bool,
    uuid: &str,
) -> Result<Value> {
    let create = json!({"tag":"create","session":s,"provider":"codex","operation":"create"});
    if !scoped_create {
        api(host, &create).await?;
    } else {
        scoped(host, uuid, &create).await?;
    }
    let start = workers::next(ws, "ensure_session").await?;
    assert_eq!(start["session"]["session_id"], s);
    assert_eq!(start["session"]["provider_account_id"], uuid);
    Ok(start)
}
pub(super) async fn adopt(host: &Process, ws: &mut Socket, wrong: bool) -> Result<()> {
    let status = json!({"tag":"status"});
    let version =
        serde_json::from_slice::<Value>(include_bytes!("../../../../plugins/codex/manifest.json"))?
            ["version"]
            .clone();
    let digest = format!("sha256:{:x}", Sha256::digest(b"generation"));
    let inventory = json!({"type":"event","event":{"event":"plugin_inventory","observed_at_ms":1,"plugins":[{
        "plugin_id":"codex","plugin_version":version,"plugin_kind":"agent_provider","generation_digest":digest,
        "contract_fingerprint":"contract","state":"active","active_session_leases":0,"replica_state":"absent","materialization_state":"not_installed"}]}});
    ws.send(Message::Text(inventory.to_string().into())).await?;
    let cmd = json!({"tag":"adopt","account_id":SECOND,"generation":7,"request_id":"login"});
    timeout(Duration::from_secs(2), async {
        while other(host, cmd.clone()).await.is_err() {
            tokio::time::sleep(Duration::from_millis(20)).await
        }
    })
    .await?;
    let q = read(ws).await.context("profile query")?;
    assert_eq!(q["command"]["command"], "query_native_profile");
    assert_eq!(q["command"]["account_id"], SECOND);
    assert_eq!(q["command"]["generation"], 7);
    assert_eq!(q["command"]["login_request_id"], "login");
    let reply = json!({"type":"event","event":{"event":"native_profile_observed","request_id":q["command"]["request_id"],"profile":{
        "account_id":if wrong{UUID}else{SECOND},"provider_id":"codex","request_id":"login","generation":7,
        "method":"chatgpt-subscription","provider_version":version,"generation_digest":digest,
        "auth_contract_fingerprint":"native","identity":{"authority":"example","subject":"synthetic"}}}});
    ws.send(Message::Text(reply.to_string().into())).await?;
    if wrong {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(other(host, status).await?["login_confirmed"], false);
    } else {
        timeout(Duration::from_secs(3), async {
            while other(host, status.clone()).await.unwrap()["login_confirmed"] != true {
                tokio::time::sleep(Duration::from_millis(20)).await
            }
        })
        .await?;
    }
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn shared_line_bad_receipt_and_suspension_are_local() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = pair(root.path(), false)?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    other(
        &host,
        json!({"tag":"open","number":1,"approval":"own login"}),
    )
    .await?;
    adopt(&host, &mut ws, true).await?;
    let first = start(&host, &mut ws, "n-a", true, UUID).await?;
    adopt(&host, &mut ws, false).await?;
    send(
        &mut ws,
        json!({"type":"snapshot","worker":snapshot(&first)}),
    )
    .await?;
    event(&mut ws, 1, json!({"event":"ready"})).await?;
    api(
        &host,
        &json!({"tag":"prompt","session":"n-a","operation":"ask","text":"test"}),
    )
    .await?;
    let prompt = workers::next(&mut ws, "prompt").await?;
    let id = &prompt["command_id"];
    event(
        &mut ws,
        2,
        json!({"event":"turn_started","turn_id":id,"command_id":id}),
    )
    .await?;
    event(&mut ws,3,json!({"event":"turn_ended","turn_id":id,"stop_reason":r#"error: Internal error: {"codexErrorInfo":"misalignmentPolicyViolation"}"#})).await?;
    assert!(!wait_holds(&host).await?.is_empty());
    workers::next(&mut ws, "hibernate_session").await?;
    assert_eq!(
        other(&host, json!({"tag":"status"})).await?["holds"],
        json!([])
    );
    let second = start(&host, &mut ws, "n-b", true, SECOND).await?;
    assert_eq!(second["session"]["provider_auth_generation"], 7);
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn lost_second_line_does_not_recover_first_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = pair(root.path(), true)?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut first = online(&host, &key, &enc).await?;
    let mut second = second_line(&host, root.path()).await?;
    other(&host, json!({"tag":"open","number":1,"approval":"allowed"})).await?;
    adopt(&host, &mut second, false).await?;
    start(&host, &mut second, "n-other", true, SECOND).await?;
    drop(second);
    timeout(Duration::from_secs(3), async {
        while host.health().await.unwrap()["machine_away_since_ms"]["second"].is_null() {
            tokio::time::sleep(Duration::from_millis(10)).await
        }
    })
    .await?;
    assert!(host.health().await?["machine_away_since_ms"]["fixture"].is_null());
    start(&host, &mut first, "n-a", true, UUID).await?;
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn full_queue_does_not_block_another_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = pair(root.path(), false)?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    other(&host, json!({"tag":"open","number":1,"approval":"allowed"})).await?;
    adopt(&host, &mut ws, false).await?;
    start(&host, &mut ws, "n-a", true, UUID).await?;
    for i in 0..128 {
        api(
            &host,
            &json!({"tag":"prompt","session":"n-a","operation":format!("ask{i}"),"text":"queued"}),
        )
        .await?;
    }
    let err = api(
        &host,
        &json!({"tag":"prompt","session":"n-a","operation":"overflow","text":"extra"}),
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("limit"), "{err}");
    start(&host, &mut ws, "n-other", true, SECOND).await?;
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn same_provider_never_falls_back_after_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = prepare(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let mut a = cfg["account"].clone();
    a["provider_account_id"] = json!(SECOND);
    cfg["accounts"] = json!({"other":a});
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let create = json!({"tag":"create","session":"n-bound","provider":"codex","operation":"create","first":"kept"});
    assert!(api(&host, &create).await.is_err());
    let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let (status, body) = host
        .request(
            "/accounts/other/v1/commands",
            Some(&create.to_string()),
            &headers,
        )
        .await?;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        serde_json::from_str::<Value>(&body)?["start"]["tag"],
        "held"
    );
    let view = Command::new(BIN)
        .arg("account")
        .arg(&path)
        .args(["--scope", "other", "status"])
        .output()?;
    assert!(view.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&view.stdout)?["login_confirmed"],
        false
    );
    host.stop().await?;
    cfg.as_object_mut().unwrap().remove("accounts");
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let item = api(&host, &json!({"tag":"history","session":"n-bound"})).await?;
    assert_eq!(item["items"][0]["text"], "kept");
    assert!(
        api(
            &host,
            &json!({"tag":"resume","session":"n-bound","operation":"resume"})
        )
        .await
        .is_err()
    );
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    start(&host, &mut ws, "n-new", false, UUID).await?;
    host.stop().await
}
#[test]
fn rejects_ambiguous_identity_and_bad_service_ids() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = setup(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    for bad in [
        "svc-1",
        "svc-zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        "bad-0123456789abcdef0123456789abcdef",
    ] {
        cfg["service_id"] = json!(bad);
        fs::write(&path, cfg.to_string())?;
        assert!(Config::read(&path).is_err());
    }
    cfg["service_id"] = json!(SERVICE);
    cfg["account"] = account();
    fs::write(&path, cfg.to_string())?;
    Config::read(&path)?;
    cfg["accounts"] = json!({"other":account()});
    fs::write(&path, cfg.to_string())?;
    assert!(Config::read(&path).is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn damaged_stored_receipt_closes_only_its_placement() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = pair(root.path(), false)?;
    {
        let db = Journal::open(&root.path().join("ledger"), &root.path().join("witness"))?;
        db.write_with(|tx| {
            assert_eq!(
                tx.execute(
                    "UPDATE native_logins SET identity_hash='invalid' WHERE scope='fixture'",
                    []
                )?,
                1
            );
            Ok(())
        })?;
    }
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    let result = scoped(
        &host,
        UUID,
        &json!({"tag":"create","session":"n-a","provider":"codex","operation":"create"}),
    )
    .await?;
    assert_eq!(result["start"]["tag"], "held");
    other(&host, json!({"tag":"open","number":1,"approval":"allowed"})).await?;
    adopt(&host, &mut ws, false).await?;
    start(&host, &mut ws, "n-b", true, SECOND).await?;
    host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn other_google_account_needs_its_machine_floor() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = placements(root.path(), false, "antigravity")?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    other(&host, json!({"tag":"open","number":1,"approval":"allowed"})).await?;
    assert!(
        other(&host, json!({"tag":"begin_login","operation":"browser"}))
            .await
            .is_err()
    );
    let held = api(
        &host,
        &json!({"tag":"create","session":"n-google","provider":"antigravity","operation":"create"}),
    )
    .await?;
    assert_eq!(held["start"]["tag"], "held");
    api(
        &host,
        &json!({"tag":"create","session":"n-a","provider":"codex","operation":"create"}),
    )
    .await?;
    let start = read(&mut ws).await?;
    let command = &start["frame"]["command"];
    assert_eq!(command["command"], "ensure_session", "{start}");
    assert_eq!(command["session"]["session_id"], "n-a");
    host.stop().await
}

const REFUSAL: &str = r#"Internal error: {"codexErrorInfo":"usageLimitExceeded"}"#;

fn crashed(start: &Value) -> Value {
    let mut w = snapshot(start);
    w["worker_epoch"] = json!(format!("broker-{}", w["session_id"].as_str().unwrap()));
    w["state"] = json!("crashed");
    w["last_runtime_seq"] = json!(0);
    w["exit_detail"] = json!(REFUSAL);
    w
}

async fn single_refusal(ack: bool) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = pair(root.path(), false)?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    other(&host, json!({"tag":"open","number":1,"approval":"allowed"})).await?;
    adopt(&host, &mut ws, false).await?;
    let a = start(&host, &mut ws, "n-a", true, UUID).await?;
    let refusal = if ack {
        json!({"type":"command_ack","session_id":"n-a","command_id":"ensure:n-a","accepted":false,"reason":REFUSAL})
    } else {
        json!({"type":"snapshot","worker":crashed(&a)})
    };
    send(&mut ws, refusal).await?;
    wait_holds(&host).await?;
    assert_eq!(
        other(&host, json!({"tag":"status"})).await?["holds"],
        json!([])
    );
    start(&host, &mut ws, "n-b", true, SECOND).await?;
    host.stop().await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn refused_ack_holds_only_its_account() -> Result<()> {
    single_refusal(true).await
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn refused_snapshot_holds_only_its_account() -> Result<()> {
    single_refusal(false).await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn refused_welcome_holds_both_accounts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = pair(root.path(), false)?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    other(&host, json!({"tag":"open","number":1,"approval":"allowed"})).await?;
    adopt(&host, &mut ws, false).await?;
    let a = start(&host, &mut ws, "n-a", true, UUID).await?;
    let b = start(&host, &mut ws, "n-b", true, SECOND).await?;
    drop(ws);
    timeout(Duration::from_secs(3), async {
        while host.health().await.unwrap()["machine_away_since_ms"]["fixture"].is_null() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    let mut ws = prove_on(&host, &key, &enc, false, "fixture").await?;
    let hello = read(&mut ws).await?;
    read(&mut ws).await?;
    let mut inv = frame("runtime");
    inv["frame"]["controller_epoch"] = hello["controller_epoch"].clone();
    inv["frame"]["workers"] = json!([crashed(&b), crashed(&a)]);
    ws.send(Message::Text(inv.to_string().into())).await?;
    wait_holds(&host).await?;
    assert!(
        !other(&host, json!({"tag":"status"})).await?["holds"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    host.stop().await
}

fn registration(root: &Path, session: &str) -> Result<Vec<u8>> {
    let db = Journal::open(&root.join("ledger"), &root.join("witness"))?;
    db.read_with(|tx| {
        Ok(tx.query_row(
            "SELECT registration FROM service_sessions WHERE session=?",
            [session],
            |r| r.get(0),
        )?)
    })
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn original_registration_stays_byte_identical() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = prepare(root.path())?;
    let host = Process::start(&path).await?;
    api(&host,&json!({"tag":"create","session":"n-old","provider":"codex","operation":"first","first":"before"})).await?;
    host.stop().await?;
    let original = registration(root.path(), "n-old")?;
    assert!(
        serde_json::from_slice::<Value>(&original)?
            .get("scope")
            .is_none()
    );
    let host = Process::start(&path).await?;
    host.stop().await?;
    assert_eq!(registration(root.path(), "n-old")?, original);
    Ok(())
}

pub(crate) async fn way_back(binary: &Path) -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = pair(root.path(), false)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg.as_object_mut().unwrap().remove("accounts");
    let previous = root.path().join("previous.json");
    fs::write(&previous, cfg.to_string())?;
    let old = Process::start_with(&previous, binary).await?;
    api(&old,&json!({"tag":"create","session":"n-old","provider":"codex","operation":"first","first":"before"})).await?;
    old.stop().await?;
    let original = registration(root.path(), "n-old")?;
    let host = Process::start(&path).await?;
    for (session, uuid) in [("n-main", UUID), ("n-extra", SECOND)] {
        scoped(&host,uuid,&json!({"tag":"create","session":session,"provider":"codex","operation":"create","first":session})).await?;
        scoped(
            &host,
            uuid,
            &json!({"tag":"prompt","session":session,"operation":"two","text":"second"}),
        )
        .await?;
    }
    host.stop().await?;
    assert_eq!(registration(root.path(), "n-old")?, original);
    let main: Value = serde_json::from_slice(&registration(root.path(), "n-main")?)?;
    assert!(main.get("scope").is_none());
    let extra: Value = serde_json::from_slice(&registration(root.path(), "n-extra")?)?;
    assert_eq!(extra["scope"], "other");
    let host = Process::start_with(&previous, binary).await?;
    for s in ["n-old", "n-main", "n-extra"] {
        let page = api(&host, &json!({"tag":"history","session":s})).await?;
        let texts: Vec<_> = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["text"].as_str().unwrap())
            .collect();
        if s == "n-old" {
            assert_eq!(texts, ["before"]);
        } else {
            assert_eq!(texts, [s, "second"]);
        }
        let start = &page["summary"]["start"];
        if s == "n-extra" {
            assert_eq!(start["tag"], "held");
            let reason = start["reason"].as_str().unwrap();
            assert!(reason.to_lowercase().contains("account"), "{reason}");
            assert!(api(&host,&json!({"tag":"prompt","session":s,"operation":"forbidden","text":"not accepted"})).await.is_err());
        } else {
            api(
                &host,
                &json!({"tag":"prompt","session":s,"operation":"still-open","text":"after"}),
            )
            .await?;
        }
    }
    host.stop().await?;
    assert_eq!(registration(root.path(), "n-old")?, original);
    let host = Process::start(&path).await?;
    let page = api(&host, &json!({"tag":"history","session":"n-extra"})).await?;
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    host.stop().await
}

pub(super) async fn second_line(host: &Process, root: &Path) -> Result<Socket> {
    let second_key = root.join("second-key");
    let encryption = STANDARD.encode([2; 32]);
    let enrollment = serde_json::to_string(&EnrollmentRequest {
        token: "second-token",
        public_key: &keypair(&second_key)?,
        encryption_public_key: &encryption,
    })?;
    let (status, reply) = host.http("/api/machine/enroll", Some(&enrollment)).await?;
    assert_eq!(status, 200);
    let receipt: Value = serde_json::from_str(&reply)?;
    assert_eq!(receipt["service_id"], SERVICE);
    assert_eq!(receipt["machine_id"], "second");
    let mut second = prove_on(host, &second_key, &encryption, false, "second").await?;
    let hello = read(&mut second).await?;
    read(&mut second).await?;
    let mut inv = frame("runtime");
    inv["frame"]["controller_epoch"] = hello["controller_epoch"].clone();
    second.send(Message::Text(inv.to_string().into())).await?;
    Ok(second)
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn relay_third_machine_keeps_its_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = relay_config(root.path())?;
    let host = Process::start(&path).await?;
    let mut second = second_line(&host, root.path()).await?;
    other(&host, json!({"tag":"open","number":1,"approval":"allowed"})).await?;
    adopt(&host, &mut second, false).await?;
    let launch = start(&host, &mut second, "n-other", true, SECOND).await?;
    assert!(launch["session"]["execution_binding"].is_null());
    send(
        &mut second,
        json!({"type":"snapshot","worker":snapshot(&launch)}),
    )
    .await?;
    send(&mut second,json!({"type":"worker_event","session_id":"n-other","worker_epoch":"w","runtime_seq":1,"event":{"event":"ready"}})).await?;
    scoped(
        &host,
        SECOND,
        &json!({"tag":"prompt","session":"n-other","operation":"say","text":"test"}),
    )
    .await?;
    let prompt = workers::next(&mut second, "prompt").await?;
    assert_eq!(prompt["session_id"], "n-other");
    assert!(host.health().await?["machine_away_since_ms"]["second"].is_null());
    host.stop().await
}

#[test]
#[ignore = "staged Pack"]
fn relay_third_machine_requires_the_enrollment_identity() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = relay_config(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["execution"]["service"] = json!(NAME);
    fs::write(&path, cfg.to_string())?;
    assert!(Config::read(&path).is_err());
    cfg["execution"]["service"] = json!(SERVICE);
    cfg["execution"]["code"] = json!("second");
    fs::write(&path, cfg.to_string())?;
    assert!(Config::read(&path).is_err());
    Ok(())
}

fn relay_config(root: &Path) -> Result<PathBuf> {
    let path = pair(root, true)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["machines"]["code"] = json!(format!("{:x}", Sha256::digest(b"code-token")));
    cfg["execution"] = json!({"worker":"fixture","code":"code","service":SERVICE,"workspace":"project","source_path":"/source","executor_digest":format!("sha256:{}","a".repeat(64))});
    fs::write(&path, cfg.to_string())?;
    Config::read(&path)?;
    Ok(path)
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn first_start_waits_for_login_and_continues_without_resume() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = pair(root.path(), false)?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    other(&host, json!({"tag":"open","number":1,"approval":"allowed"})).await?;
    let create = json!({"tag":"create","session":"n-other","provider":"codex","operation":"create","first":"kept"});
    let result = scoped(&host, SECOND, &create).await?;
    assert_eq!(result["start"]["tag"], "held");
    assert!(
        result["start"]["reason"]
            .as_str()
            .unwrap()
            .contains("login"),
        "{result}"
    );
    // A receipt for the other account cannot release this start.
    adopt(&host, &mut ws, true).await?;
    adopt(&host, &mut ws, false).await?;
    let start = timeout(
        Duration::from_secs(4),
        workers::next(&mut ws, "ensure_session"),
    )
    .await??;
    assert_eq!(start["session"]["session_id"], "n-other");
    assert_eq!(start["session"]["provider_account_id"], SECOND);
    assert_eq!(start["session"]["provider_auth_generation"], 7);
    send(
        &mut ws,
        json!({"type":"snapshot","worker":snapshot(&start)}),
    )
    .await?;
    send(&mut ws,json!({"type":"worker_event","session_id":"n-other","worker_epoch":"w","runtime_seq":1,"event":{"event":"status","state":"running"}})).await?;
    let prompt = workers::next(&mut ws, "prompt").await?;
    assert_eq!(prompt["session_id"], "n-other");
    assert_eq!(prompt["content"][0]["text"], "kept", "{prompt}");
    host.stop().await
}

/// Two accounts, two places, both at work, and a third session of the second
/// account waits. Then that account gets a hold.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_held_account_takes_no_place_of_another_one() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = pair(root.path(), false)?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    for key in ["sessions_at_once", "turns_at_once"] {
        cfg["accounts"]["other"]["policy"]["limits"][key] = json!(2);
    }
    fs::write(&path, cfg.to_string())?;
    capacity(root.path(), 2, false)?;
    let host = Process::start(&path).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    other(&host, json!({"tag":"open","number":1,"approval":"allowed"})).await?;
    adopt(&host, &mut ws, false).await?;
    let mut turns = vec![];
    for (session, account) in [("n-a", UUID), ("n-b", SECOND)] {
        let first = start(&host, &mut ws, session, true, account).await?;
        let snapshot = json!({"type":"snapshot","worker":snapshot(&first)});
        send(&mut ws, snapshot).await?;
        says(&mut ws, session, 1, json!({"event":"ready"})).await?;
        let ask = json!({"tag":"prompt","session":session,"operation":format!("ask-{session}"),"text":"test"});
        scoped(&host, account, &ask).await?;
        let id = workers::next(&mut ws, "prompt").await?["command_id"].clone();
        let thread =
            json!({"event":"agent_session_id","agent_session_id":session,"materialized":true});
        says(&mut ws, session, 2, thread).await?;
        let began = json!({"event":"turn_started","turn_id":id,"command_id":id});
        says(&mut ws, session, 3, began).await?;
        turns.push(id);
    }
    let create = json!({"tag":"create","session":"n-c","provider":"codex","operation":"create"});
    scoped(&host, SECOND, &create).await?;
    let ask = json!({"tag":"prompt","session":"n-c","operation":"ask-n-c","text":"test"});
    scoped(&host, SECOND, &ask).await?;
    let quiet = async |ws: &mut Socket| -> Result<()> {
        let sleep = workers::next(ws, "hibernate_session");
        match timeout(Duration::from_millis(2500), sleep).await {
            Ok(frame) => anyhow::bail!("{frame:?}"),
            Err(_) => Ok(()),
        }
    };
    quiet(&mut ws).await.context("both are at work")?;
    let error = r#"error: Internal error: {"codexErrorInfo":"usageLimitExceeded"}"#;
    for (session, id, reason) in [("n-b", &turns[1], error), ("n-a", &turns[0], "EndTurn")] {
        let end = json!({"event":"turn_ended","turn_id":id,"stop_reason":reason});
        says(&mut ws, session, 4, end).await?;
        quiet(&mut ws)
            .await
            .with_context(|| format!("{session} is idle"))?;
    }
    let holds = other(&host, json!({"tag":"status"})).await?["holds"].clone();
    for h in holds.as_array().context("holds")? {
        let release = json!({"tag":"release","id":h["id"],"reason":h["reason"]});
        other(&host, release).await?;
    }
    workers::next(&mut ws, "hibernate_session").await?;
    host.stop().await
}

async fn says(ws: &mut Socket, session: &str, seq: u64, event: Value) -> Result<()> {
    let frame = json!({"type":"worker_event","session_id":session,"worker_epoch":"w","runtime_seq":seq,"event":event});
    send(ws, frame).await
}

#[path = "rollback_projects.rs"]
pub(crate) mod rollback_projects;

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_full_machine_takes_an_idle_place_of_another_account() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = pair(root.path(), false)?;
    capacity(root.path(), 1, false)?;
    let host = Process::start(&cfg).await?;
    let (key, enc) = enroll(&host, root.path()).await?;
    let mut ws = online(&host, &key, &enc).await?;
    other(&host, json!({"tag":"open","number":1,"approval":"allowed"})).await?;
    adopt(&host, &mut ws, false).await?;
    let first = start(&host, &mut ws, "n-a", true, UUID).await?;
    let create = json!({"tag":"create","session":"n-b","provider":"codex","operation":"create"});
    scoped(&host, SECOND, &create).await?;
    let worker = json!({"type":"snapshot","worker":snapshot(&first)});
    send(&mut ws, worker).await?;
    event(&mut ws, 1, json!({"event":"ready"})).await?;
    let ask = json!({"tag":"prompt","session":"n-a","operation":"ask","text":"test"});
    scoped(&host, UUID, &ask).await?;
    let prompt = workers::next(&mut ws, "prompt").await?;
    let id = &prompt["command_id"];
    for (seq, body) in [
        (
            2,
            json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
        ),
        (
            3,
            json!({"event":"turn_started","turn_id":id,"command_id":id}),
        ),
        (
            4,
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ),
    ] {
        event(&mut ws, seq, body).await?;
    }
    let sleep = workers::next(&mut ws, "hibernate_session").await?;
    assert_eq!(sleep["session_id"], "n-a");
    let mut ended = snapshot(&first);
    ended["state"] = json!("exited");
    ended["exit_detail"] = json!("hibernated");
    ended["last_runtime_seq"] = json!(4);
    send(&mut ws, json!({"type":"snapshot","worker":ended})).await?;
    let second = workers::next(&mut ws, "ensure_session").await?;
    assert_eq!(second["session"]["provider_account_id"], SECOND);
    host.stop().await
}
