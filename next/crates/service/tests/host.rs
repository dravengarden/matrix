#![cfg(feature = "server")]
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use ledger::Journal;
use pack_host::Directory;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use service::host::Config;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

const BIN: &str = env!("CARGO_BIN_EXE_service");
const SERVICE_ID: &str = "svc-0123456789abcdef0123456789abcdef";
const NAME: &str = "service.invalid";
const TOKEN: &str = "synthetic-one-use-token";
// Enrollment bodies copied from components/machine/src/machine_cli.rs at 38ca607887ced36f5b2d875107a5973736addc23.
#[derive(Serialize)]
struct EnrollmentRequest<'a> {
    token: &'a str,
    public_key: &'a str,
    encryption_public_key: &'a str,
}

#[derive(Deserialize)]
struct EnrollmentResponse {
    service_id: String,
    machine_id: String,
    fingerprint: String,
}

fn setup(root: &Path) -> Result<PathBuf> {
    let session = root.join("session");
    let provider = root.join("provider");
    let replay = root.join("replay");
    for (dir, manifest) in [
        (
            &session,
            json!({"id":"session","version":"1","actors":["session"],"contract_version":"1","requested_rights":[],"settings_schema":"{}"}),
        ),
        (
            &provider,
            json!({"id":"fixture","version":"1","actors":[],"contract_version":"1","requested_rights":[],"settings_schema":"{}","machine_program":"fixture"}),
        ),
    ] {
        fs::create_dir(dir)?;
        fs::write(dir.join("manifest.json"), manifest.to_string())?;
    }
    fs::write(
        session.join("index.js"),
        "export function turn(){return {state:'',log:[],messages:[],timers:[],effects:[]}}",
    )?;
    fs::write(
        &replay,
        r#"{"now_ms":0,"input_id":"test","state":"","input":{"tag":"message","payload":"test"}}
{"state":"","log":[],"messages":[],"timers":[],"effects":[]}"#,
    )?;
    fs::create_dir(root.join("page"))?;
    fs::create_dir(root.join("backups"))?;
    for f in ["index.html", "app.js", "app.css"] {
        fs::write(root.join("page").join(f), f)?;
    }
    use std::os::unix::fs::PermissionsExt;
    let secret = root.join("client");
    fs::write(&secret, include_bytes!("../../signin/testdata/client.json"))?;
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o600))?;
    let config = root.join("settings.json");
    fs::write(&config,json!({
        "listen":SocketAddr::from((Ipv4Addr::LOCALHOST,0)),"public_name":NAME,"service_id":SERVICE_ID,"scope":"fixture",
        "signin":{"issuer":"https://issuer.test/oauth2/v4","client_id":"AQEBAQEBAQEBAQEBAQEBAQ","owner":"person",
        "account_epoch":5,"key_generation":3,"capability_generation":2,
        "public_origin":format!("https://{NAME}"),"client_secret_file":secret,"session_seconds":600,"state_dir":root.join("auth")},
        "ledger":root.join("ledger"),"witness":root.join("witness"),"page":root.join("page"),"backup":root.join("backups"),
        "plugins":[{"directory":session,"digest":Directory::read(&session)?.digest(),"replay":replay},
            {"directory":provider,"digest":Directory::read(&provider)?.digest()}],
        "provider_kinds":{(Directory::read(&provider)?.digest()):"codex"},
        "machines":{"fixture":format!("{:x}",Sha256::digest(TOKEN.as_bytes()))}
    }).to_string())?;
    Ok(config)
}

#[tokio::test]
async fn fail_closed_start() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let config = setup(temp.path())?;
    let good: Value = serde_json::from_slice(&fs::read(&config)?)?;
    Config::read(&config)?;
    for field in [
        "listen",
        "ledger",
        "witness",
        "page",
        "plugins",
        "public_name",
        "machines",
        "scope",
        "signin",
    ] {
        let mut bad = good.clone();
        bad.as_object_mut().unwrap().remove(field);
        fs::write(&config, bad.to_string())?;
        assert!(Config::read(&config).is_err(), "{field}");
    }
    // A fault in this one costs translation only, but the operator's check names it.
    assert!(Config::check(&config).is_err());
    fs::write(&config, good.to_string())?;
    Config::check(&config)?;
    for translation in [
        json!({"socket":"/run/s"}),
        json!({"socket":"s","destination":"api.example.invalid"}),
        json!({"socket":7,"destination":"api.example.invalid"}),
        json!({"socket":"/run/s","destination":"api.example.invalid","more":1}),
        json!("on"),
    ] {
        let mut bad = good.clone();
        bad["settings_translation"] = translation;
        fs::write(&config, bad.to_string())?;
        Config::read(&config)?;
        let checked = tokio::process::Command::new(BIN)
            .arg("--check-config")
            .arg(&config)
            .output()
            .await?;
        assert!(!checked.status.success());
        let why = String::from_utf8(checked.stderr)?;
        assert!(why.contains("translat"), "{why}");
    }
    let mut bad = good.clone();
    bad["plugins"][0]["digest"] = json!("0".repeat(64));
    fs::write(&config, bad.to_string())?;
    assert!(Config::read(&config)?.catalog().await.is_err());
    fs::write(&config, good.to_string())?;
    let cfg = Config::read(&config)?;
    assert!(service::host::serve(cfg).await.is_err());
    for f in ["app.js", "index.html", "app.css"] {
        fs::remove_file(temp.path().join("page").join(f))?;
        assert!(Config::read(&config).is_err(), "{f}");
        fs::write(temp.path().join("page").join(f), f)?;
    }
    Ok(())
}

#[test]
fn display_names_need_one_clear_target() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let config = setup(temp.path())?;
    let good: Value = serde_json::from_slice(&fs::read(&config)?)?;
    for (names, accepted) in [
        (
            json!({"machines":{"fixture":"studio"},"accounts":{"fixture":"Main account"}}),
            true,
        ),
        (json!({"machines":{"fixture":"fixture"}}), true),
        (json!({"machines":{"absent":"studio"}}), false),
        (json!({"machines":{"fixture":"two words"}}), true),
        (json!({"machines":{"fixture":"studio.one"}}), true),
        (json!({"machines":{"fixture":" "}}), false),
        (json!({"machines":{"fixture":"stu\u{202e}dio"}}), false),
        (json!({"accounts":{"fixture":"Main\u{200b}"}}), false),
        (json!({"accounts":{"absent":"Main account"}}), false),
        (json!({"accounts":{"fixture":" "}}), false),
        (json!({"accounts":{"fixture":"two\nlines"}}), false),
        (json!({"accounts":{"fixture":"x".repeat(65)}}), false),
        (json!({"people":{}}), false),
    ] {
        let mut cfg = good.clone();
        cfg["display_names"] = names.clone();
        fs::write(&config, cfg.to_string())?;
        assert_eq!(Config::read(&config).is_ok(), accepted, "{names}");
    }
    // A second Machine may not lose its own ID to the name of the first.
    let mut cfg = good.clone();
    cfg["machines"]["other"] = json!("a".repeat(64));
    for (names, accepted) in [
        (json!({"fixture":"studio","other":"office"}), true),
        (json!({"fixture":"studio","other":"studio"}), false),
        (json!({"fixture":"other"}), false),
    ] {
        cfg["display_names"] = json!({"machines":names});
        fs::write(&config, cfg.to_string())?;
        assert_eq!(Config::read(&config).is_ok(), accepted, "{names}");
    }
    Ok(())
}

/// Which Machines share the Google sign-in is a list in the settings, of any length.
#[test]
fn only_listed_and_proven_machines_share_the_google_sign_in() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let config = setup(temp.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&config)?)?;
    let names = ["hawk", "falcon", "head", "later"];
    let places: Vec<_> = names
        .iter()
        .map(|m| json!({"machine":m,"exit":"192.0.2.10","network":"ipv4_only_v1"}))
        .collect();
    let mut policy: Value =
        serde_json::from_slice(include_bytes!("../../../host/accounts/antigravity.json"))?;
    policy["places"] = json!(places);
    policy["own_login_allowed"] = json!(true);
    let plugin: Value =
        serde_json::from_slice(include_bytes!("../../../plugins/antigravity/account.json"))?;
    cfg["account_vault"] = json!(temp.path().join("vault"));
    cfg["shared_provider_machines"] = json!(names);
    for (i, name) in names.iter().enumerate() {
        cfg["machines"][name] = json!(format!("{i}").repeat(64));
        cfg["floors"][name] = json!({"path":"/fixture","digest":"a".repeat(64)});
        let scope = if i == 0 {
            "google".into()
        } else {
            format!("google-{name}")
        };
        cfg["accounts"][scope] = json!({
            "policy":policy,"plugin":plugin,"place":places[i],"one_sign_in":"google",
            "service_signer":"/signer","provider_directory":"/provider","provider_policy":"/grant",
            "auth_contract_fingerprint":"contract","admitted":true,"provider":"antigravity",
            "provider_account_id":"11111111-2222-4333-8444-555555555555","provider_version":"1",
            "provider_generation_digest":"digest","generation":"worker","cwd":"/"});
    }
    let accepted = |cfg: &Value| -> Result<bool> {
        fs::write(&config, cfg.to_string())?;
        Ok(Config::read(&config).is_ok())
    };
    fs::write(&config, cfg.to_string())?;
    Config::read(&config)?;
    for name in names {
        let mut bad = cfg.clone();
        bad["shared_provider_machines"] =
            json!(names.iter().filter(|n| **n != name).collect::<Vec<_>>());
        assert!(!accepted(&bad)?, "{name} is not listed");
        let mut bad = cfg.clone();
        bad["floors"].as_object_mut().unwrap().remove(name);
        assert!(!accepted(&bad)?, "{name} has no network rule");
    }
    Ok(())
}

async fn admin(cfg: &Path, action: &str, kind: &str, name: &str) -> Result<String> {
    let result = tokio::process::Command::new(BIN)
        .arg("credentials")
        .arg(cfg)
        .args([action, kind, name])
        .output()
        .await?;
    ensure!(result.status.success(), "credential admin refused");
    Ok(String::from_utf8(result.stdout)?.trim().to_owned())
}

struct Process {
    clock: Option<Clock>,
    ledger: PathBuf,
    child: tokio::process::Child,
    addr: SocketAddr,
}
impl Process {
    async fn start(config: &Path) -> Result<Self> {
        Self::start_with(config, Path::new(BIN)).await
    }
    async fn start_with(config: &Path, binary: &Path) -> Result<Self> {
        Self::launch(config, tokio::process::Command::new(binary)).await
    }
    async fn launch(config: &Path, mut program: tokio::process::Command) -> Result<Self> {
        let child = program
            .arg("--config")
            .arg(config)
            .kill_on_drop(true)
            .stdout(Stdio::piped())
            .spawn()?;
        Self::listener(config, child, false).await
    }
    async fn listener(
        config: &Path,
        mut child: tokio::process::Child,
        harness: bool,
    ) -> Result<Self> {
        let mut lines = BufReader::new(child.stdout.as_mut().unwrap()).lines();
        let addr = awaited(async {
            loop {
                let line = lines.next_line().await?.context("no listener")?;
                if harness && (line.is_empty() || line == "running 1 test") {
                    continue;
                }
                return Ok::<SocketAddr, anyhow::Error>(line.parse()?);
            }
        })
        .await?;
        let settings: Value = serde_json::from_slice(&fs::read(config)?)?;
        let ledger = PathBuf::from(settings["ledger"].as_str().context("fixture ledger")?)
            .join("ledger.sqlite");
        Ok(Self {
            child,
            clock: None,
            addr,
            ledger,
        })
    }
    async fn http(&self, path: &str, body: Option<&str>) -> Result<(u16, String)> {
        self.request(path, body, "").await
    }
    async fn request(
        &self,
        path: &str,
        body: Option<&str>,
        headers: &str,
    ) -> Result<(u16, String)> {
        self.request_at(NAME, path, body, headers).await
    }
    async fn request_at(
        &self,
        host: &str,
        path: &str,
        body: Option<&str>,
        headers: &str,
    ) -> Result<(u16, String)> {
        let method = if body.is_some() { "POST" } else { "GET" };
        self.request_method(method, host, path, body, headers).await
    }
    async fn request_method(
        &self,
        method: &str,
        host: &str,
        path: &str,
        body: Option<&str>,
        headers: &str,
    ) -> Result<(u16, String)> {
        let text = self.raw(method, host, path, body, headers).await?;
        let (head, body) = text.split_once("\r\n\r\n").context("HTTP")?;
        Ok((head[9..12].parse()?, body.to_owned()))
    }
    /// The whole answer as it came.
    async fn raw(
        &self,
        method: &str,
        host: &str,
        path: &str,
        body: Option<&str>,
        headers: &str,
    ) -> Result<String> {
        let mut stream = TcpStream::connect(self.addr).await?;
        let body = body.unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await?;
        let mut text = String::new();
        awaited(stream.read_to_string(&mut text)).await?;
        Ok(text)
    }
    async fn health(&self) -> Result<Value> {
        Ok(serde_json::from_str(&self.http("/healthz", None).await?.1)?)
    }
    async fn stop(mut self) -> Result<()> {
        ensure!(
            Command::new("kill")
                .arg("-TERM")
                .arg(self.child.id().unwrap().to_string())
                .status()?
                .success()
        );
        let ended = within(
            Duration::from_secs(20),
            "the limits of a stop add up to 14 s, whatever is still open",
            self.child.wait(),
        );
        ensure!(ended.await?.success(), "unclean exit");
        // Exercise the real return reader on every cleanly stopped test
        // service, including scenarios outside the all-offers fixture.
        let db = rusqlite::Connection::open_with_flags(
            self.ledger,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        service::join::return_check::records(&db)
    }
}
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
async fn read(socket: &mut Socket) -> Result<Value> {
    let frame = read_any(socket).await?;
    if frame["type"] == "command" {
        assert!(
            matches!(
                frame["command"]["command"].as_str(),
                Some(
                    "execution"
                        | "managed_call_reply"
                        | "begin_native_login"
                        | "query_native_profile"
                        | "cancel_login_request"
                        | "adapter_request"
                )
            ),
            "{frame}"
        );
    }
    assert_ne!(frame["frame"]["command"]["command"], "stop_session");
    Ok(frame)
}
/// Also the clean-up after a deletion for good. No other test may see that.
async fn read_any(socket: &mut Socket) -> Result<Value> {
    // One limit for all: the pings of the service must not stretch it.
    awaited(async {
        loop {
            let message = socket.next().await.context("closed")??;
            if let Message::Ping(bytes) = &message
                && let Some(facts) = floor::reply(bytes)?
            {
                socket.send(Message::Text(facts.into())).await?;
                continue;
            }
            return Ok(serde_json::from_str(message.to_text()?)?);
        }
    })
    .await
}
fn keypair(path: &Path) -> Result<String> {
    ensure!(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
            .arg(path)
            .status()?
            .success()
    );
    Ok(fs::read_to_string(path.with_extension("pub"))?
        .trim()
        .to_owned())
}
fn sign(key: &Path, proof: &[u8]) -> Result<String> {
    let mut cmd = Command::new("ssh-keygen")
        .args(["-q", "-Y", "sign", "-n", "cowboy-machine-v1", "-f"])
        .arg(key)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    cmd.stdin.take().unwrap().write_all(proof)?;
    let output = cmd.wait_with_output()?;
    ensure!(output.status.success());
    Ok(String::from_utf8(output.stdout)?)
}
fn frame(kind: &str) -> Value {
    include_str!("../../../fixtures/machine-wire/turn.tsv")
        .lines()
        .filter_map(|line| {
            let text = line.strip_prefix("machine\t")?;
            let value: Value = serde_json::from_str(text).unwrap();
            (value["type"] == kind).then_some(value)
        })
        .next()
        .unwrap()
}
async fn challenge(process: &Process) -> Result<(Socket, Value)> {
    let mut req = format!("ws://{}/api/machine/connect", process.addr).into_client_request()?;
    req.headers_mut().insert("host", NAME.parse()?);
    let (mut socket, _) = connect_async(req).await?;
    let challenge = read(&mut socket).await?;
    assert_eq!(challenge["proof_version"], 3);
    floor::connected(&challenge);
    Ok((socket, challenge))
}
async fn dial(process: &Process, key: &Path, encryption: &str) -> Result<Socket> {
    prove(process, key, encryption, false).await
}
async fn prove(process: &Process, key: &Path, encryption: &str, large: bool) -> Result<Socket> {
    prove_on(process, key, encryption, large, "fixture").await
}
async fn prove_on(
    process: &Process,
    key: &Path,
    encryption: &str,
    large: bool,
    machine: &str,
) -> Result<Socket> {
    prove_roots(
        process,
        key,
        encryption,
        large,
        machine,
        "test",
        &["/", "/source"],
    )
    .await
}
async fn prove_roots(
    process: &Process,
    key: &Path,
    encryption: &str,
    large: bool,
    machine: &str,
    build: &str,
    roots: &[&str],
) -> Result<Socket> {
    let challenge = challenge(process).await?;
    prove_to(
        process, challenge, key, encryption, large, machine, build, roots,
    )
    .await
}
#[allow(clippy::too_many_arguments)]
async fn prove_to(
    process: &Process,
    (mut socket, challenge): (Socket, Value),
    key: &Path,
    encryption: &str,
    large: bool,
    machine: &str,
    build: &str,
    roots: &[&str],
) -> Result<Socket> {
    let id = challenge["challenge_id"].as_str().unwrap();
    let nonce = challenge["nonce"].as_str().unwrap();
    let expiry = challenge["expires_at_ms"].to_string();
    let mut hello = frame("hello");
    hello["hello"]["machine_id"] = json!(machine);
    hello["hello"]["host_build"] = json!(build);
    hello["hello"]["workspaces"]=json!(roots.iter().enumerate().map(|(i,p)|json!({"id":format!("project-{i}"),"display_name":"Demo","canonical_path":p})).collect::<Vec<_>>());
    let fields = [
        id,
        nonce,
        &expiry,
        machine,
        "linux",
        "test",
        "outbound_tls",
        "1",
        "81",
        "1",
        "13",
        build,
    ];
    let mut proof = String::from("cowboy-machine-proof-v1\n");
    for field in fields {
        proof += &format!("{}:{field}\n", field.len());
    }
    proof += &format!(
        "cowboy-machine-proof-v2\n{}:{encryption}\ncowboy-machine-proof-v3\nplugin-contracts:absent\n",
        encryption.len()
    );
    hello["hello"]["challenge_id"] = json!(id);
    hello["hello"]["challenge_signature"] = json!(sign(key, proof.as_bytes())?);
    hello["hello"]["encryption_public_key"] = json!(encryption);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut text = hello.to_string();
    if large {
        // Advance the actual proof deadline and account for the same elapsed
        // time on the fast Machine's wall clock, which Tokio cannot move.
        const WAIT: Duration = Duration::from_millis(2100);
        process.advance(WAIT).await?;
        let ahead = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis()
            + WAIT.as_millis()
            + 10_000;
        ensure!(
            u128::from(challenge["expires_at_ms"].as_u64().unwrap()) > ahead,
            "challenge expired on fast Machine"
        );
        // JSON whitespace keeps the same signed contents at the wire limit.
        text.push_str(&" ".repeat(65_535 - text.len()));
    }
    socket.send(Message::Text(text.into())).await?;
    Ok(socket)
}
async fn online(process: &Process, key: &Path, encryption: &str) -> Result<Socket> {
    let mut socket = dial(process, key, encryption).await?;
    let mut fake = machine_fake::Machine::new(&machine_fake::Store::default(), None);
    for _ in 0..2 {
        let msg = read(&mut socket).await?;
        machine_link::Channel::control(&mut fake, &msg.to_string()).unwrap();
    }
    assert_eq!(fake.sent()[0]["type"], "welcome");
    assert_eq!(fake.sent()[1]["frame"]["type"], "hello");
    let mut inventory = frame("runtime");
    inventory["frame"]["controller_epoch"] = fake.sent()[0]["controller_epoch"].clone();
    socket
        .send(Message::Text(inventory.to_string().into()))
        .await?;
    let skew = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis()
        + 300000;
    socket
        .send(Message::Text(
            json!({"type":"heartbeat","sent_at_ms":skew})
                .to_string()
                .into(),
        ))
        .await?;
    awaited(async {
        while !process.health().await?["machine_away_since_ms"]["fixture"].is_null() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?;
    Ok(socket)
}
async fn closed(socket: &mut Socket) -> Result<()> {
    assert!(matches!(
        within(
            Duration::from_secs(8),
            "closed by a decision, not by the 10 s for a proof or the 30 s of silence",
            socket.next()
        )
        .await,
        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
    ));
    Ok(())
}
#[tokio::test]
async fn enrolled_identity_reconnect_health_and_sigterm() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let cfg = setup(root)?;
    ensure!(
        Command::new(BIN)
            .arg("--init")
            .arg(&cfg)
            .status()?
            .success()
    );
    let first = Process::start(&cfg).await?;
    let state = first.health().await?;
    assert_eq!(state["blocked"], false);
    assert!(state["machine_away_since_ms"]["fixture"].is_number());

    assert_eq!(first.http("/app.js", None).await?.1, "app.js");
    assert_eq!(first.http("/v1/commands", Some("{}")).await?.0, 401);
    let key = root.join("key");
    let other = root.join("other");
    keypair(&other)?;
    let public = keypair(&key)?;
    let encryption = STANDARD.encode([1; 32]);
    let enroll = |token| {
        serde_json::to_string(&EnrollmentRequest {
            token,
            public_key: &public,
            encryption_public_key: &encryption,
        })
        .unwrap()
    };
    let path = "/api/machine/enroll";
    assert_eq!(first.http(path, Some(&enroll("wrong"))).await?.0, 403);
    let body = enroll(TOKEN);
    // Invalid key material must leave the same one-use token available.
    let invalid = body.replace(&encryption, &STANDARD.encode([0; 32]));
    assert_ne!(body, invalid);
    assert_eq!(first.http(path, Some(&invalid)).await?.0, 403);
    let (a, b) = tokio::try_join!(first.http(path, Some(&body)), first.http(path, Some(&body)))?;
    let (winner, other_result) = if a.0 == 200 { (a, b) } else { (b, a) };
    assert_eq!(winner.0, 200);
    assert_eq!(other_result.0, 403);
    let response: EnrollmentResponse = serde_json::from_str(&winner.1)?;
    assert_eq!(response.service_id, SERVICE_ID);
    assert_eq!(response.machine_id, "fixture");
    assert!(response.fingerprint.starts_with("SHA256:"));
    first.stop().await?;
    let db = Journal::open(&root.join("ledger"), &root.join("witness"))?;
    let backups = root.join("copies");
    fs::create_dir(&backups)?;
    db.backup(&backups)?;
    let backup = db.last_backup_ms()?.unwrap();
    drop(db);
    let second = Process::clocked(&cfg).await?;
    assert!(second.health().await?["last_backup_ms"].as_u64().unwrap() >= backup);
    assert_eq!(second.http(path, Some(&body)).await?.0, 403);
    let mut full = prove(&second, &key, &encryption, true).await?;
    assert_eq!(read(&mut full).await?["type"], "welcome");
    let mut a = online(&second, &key, &encryption).await?;
    closed(&mut dial(&second, &other, &encryption).await?).await?;
    closed(&mut dial(&second, &key, &STANDARD.encode([2; 32])).await?).await?;
    a.send(Message::Ping(b"still here".to_vec().into())).await?;
    assert_eq!(
        awaited(a.next()).await.context("live socket cut")??,
        Message::Pong(b"still here".to_vec().into())
    );
    assert!(second.health().await?["machine_away_since_ms"]["fixture"].is_null());
    let mut b = online(&second, &key, &encryption).await?;
    closed(&mut a).await?;
    let registry = root.join("witness.machines");
    let saved = fs::read(&registry)?;
    fs::remove_file(&registry)?;
    closed(&mut b).await?;
    assert!(second.health().await?["machine_away_since_ms"]["fixture"].is_number());
    fs::write(&registry, saved)?;
    let mut live = online(&second, &key, &encryption).await?;
    second.stop().await?;
    closed(&mut live).await?;
    Ok(())
}

/// A new token for a name that is taken does not replace the Machine behind it.
#[tokio::test]
async fn a_second_machine_cannot_enrol_under_a_taken_name() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let path = setup(root)?;
    ensure!(
        Command::new(BIN)
            .arg("--init")
            .arg(&path)
            .status()?
            .success()
    );
    let (first, second) = (root.join("first"), root.join("second"));
    let encryption = STANDARD.encode([1; 32]);
    let ask = |token, public: &str| {
        serde_json::to_string(&EnrollmentRequest {
            token,
            public_key: public,
            encryption_public_key: &encryption,
        })
    };
    let url = "/api/machine/enroll";
    let host = Process::start(&path).await?;
    let body = ask(TOKEN, &keypair(&first)?)?;
    assert_eq!(host.http(url, Some(&body)).await?.0, 200);
    host.stop().await?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg["machines"]["fixture"] = json!(format!("{:x}", Sha256::digest("fresh")));
    fs::write(&path, cfg.to_string())?;
    let host = Process::start(&path).await?;
    let body = ask("fresh", &keypair(&second)?)?;
    assert_eq!(host.http(url, Some(&body)).await?.0, 403);
    closed(&mut dial(&host, &second, &encryption).await?).await?;
    online(&host, &first, &encryption).await?;
    host.stop().await?;
    Ok(())
}

#[tokio::test]
async fn restore_is_visible_and_no_enrolment_is_possible() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg = setup(temp.path())?;
    ensure!(
        Command::new(BIN)
            .arg("--init")
            .arg(&cfg)
            .status()?
            .success()
    );
    fs::write(temp.path().join("witness"), [7; 32])?;
    let process = Process::start(&cfg).await?;
    assert_eq!(process.http("/healthz", None).await?.0, 503);
    assert_eq!(process.health().await?["blocked"], true);
    let text = include_str!("../../../fixtures/machine-wire/enroll-request.json");
    assert_eq!(
        process.http("/api/machine/enroll", Some(text)).await?.0,
        503
    );
    process.stop().await?;
    Ok(())
}

#[tokio::test]
async fn a_lost_service_comes_back_from_its_copy_alone() -> Result<()> {
    let run = |mode: &str, cfg: &Path| Command::new(BIN).arg(mode).arg(cfg).output();
    let old = tempfile::tempdir()?;
    let cfg = setup(old.path())?;
    ensure!(run("--init", &cfg)?.status.success());
    // A running service is never released, and a live ledger is no copy.
    ensure!(!run("--release-restored", &cfg)?.status.success());
    let host = Process::start(&cfg).await?;
    websocket::enroll(&host, old.path()).await?;
    let copy = awaited(async {
        loop {
            for file in fs::read_dir(old.path().join("backups"))? {
                let file = file?;
                if file.file_name().to_string_lossy().starts_with("ledger-") {
                    return Ok::<_, anyhow::Error>(file.path());
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    host.stop().await?;

    let new = tempfile::tempdir()?;
    let cfg = setup(new.path())?;
    ensure!(!run("--restore", &cfg)?.status.success());
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(new.path().join("ledger"))?;
    let ledger = new.path().join("ledger/ledger.sqlite");
    // Each refusal writes nothing, so the good copy still comes back after it.
    let refused = |why: &str| -> Result<()> {
        let out = run("--restore", &cfg)?;
        let error = String::from_utf8_lossy(&out.stderr).into_owned();
        ensure!(
            !out.status.success() && error.contains(why),
            "{why}: {error}"
        );
        for name in ["witness", "witness.machines", "witness.spent", "key"] {
            ensure!(!new.path().join(name).exists(), "{why} left {name}");
        }
        Ok(())
    };
    fs::copy(&copy, &ledger)?;
    if let Some(previous) = std::env::var_os("PREVIOUS_SERVICE_TEST_BIN") {
        let out = Command::new(previous).arg("--restore").arg(&cfg).output()?;
        let error = String::from_utf8_lossy(&out.stderr);
        eprintln!("{error}");
        ensure!(!out.status.success() && error.contains("use a newer Matrix release"));
        ensure!(fs::read(&copy)? == fs::read(&ledger)?);
        ensure!(!new.path().join("witness").exists());
    }
    rusqlite::Connection::open(&ledger)?
        .execute_batch("PRAGMA journal_mode=DELETE; CREATE TABLE service_new_queue(id)")?;
    refused("service_new_queue")?;
    let mut bytes = fs::read(&copy)?;
    // The first page has the header and the schema, it stays readable.
    let half = bytes.len() / 2;
    bytes[half..].fill(0x5a);
    fs::write(&ledger, bytes)?;
    refused("damaged")?;
    fs::copy(&copy, &ledger)?;
    let session = new.path().join("auth/sessions/old");
    fs::create_dir_all(session.parent().unwrap())?;
    fs::write(&session, "from the lost host")?;
    refused("sign-in")?;
    fs::remove_dir_all(new.path().join("auth"))?;
    let out = run("--restore", &cfg)?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    ensure!(String::from_utf8_lossy(&out.stdout).contains(r#""blocked":true"#));
    ensure!(!run("--restore", &cfg)?.status.success(), "only once");
    // Until a person releases it, it does not serve.
    ensure!(Process::start(&cfg).await.is_err());
    ensure!(run("--release-restored", &cfg)?.status.success());
    let host = Process::start(&cfg).await?;
    assert_eq!(host.http("/healthz", None).await?.0, 200);
    // The registry of Machines was empty, so the Machine enrols again.
    websocket::enroll(&host, new.path()).await?;
    host.stop().await
}

#[tokio::test]
async fn missing_registry_never_reopens_enrolment() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg = setup(temp.path())?;
    ensure!(
        Command::new(BIN)
            .arg("--init")
            .arg(&cfg)
            .status()?
            .success()
    );
    fs::remove_file(temp.path().join("witness.machines"))?;
    assert!(Process::start(&cfg).await.is_err());
    Ok(())
}

#[tokio::test]
async fn backup_after_return_preserves_empty_and_populated_unknown_tables() -> Result<()> {
    let root = tempfile::tempdir()?;
    let cfg = setup(root.path())?;
    ensure!(
        Command::new(BIN)
            .arg("--init")
            .arg(&cfg)
            .status()?
            .success()
    );
    let copies = root.path().join("backups");
    let ledger = root.path().join("ledger");
    let db = Journal::open(&ledger, &root.path().join("witness"))?;
    let plain = db.backup(&copies)?;
    drop(db);
    let host = Process::start(&cfg).await?;
    let result = copies.join("backup-result");
    awaited(async {
        while !result.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    host.stop().await?;
    assert_eq!(fs::read_to_string(&result)?.trim(), "ok");
    let packed = fs::read_dir(&copies)?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.to_string_lossy().contains(".checked2-"))
        .context("no checked backup")?;
    let hash = format!("{:x}", Sha256::digest(fs::read(&packed)?));
    assert!(packed.to_string_lossy().contains(&hash));

    // An empty newer table survives a return. Once populated it changes
    // which reader is required, without stopping publication.
    for sql in [
        "CREATE TABLE service_new_queue(id)",
        "INSERT INTO service_new_queue VALUES(23)",
    ] {
        fs::remove_file(&result)?;
        rusqlite::Connection::open(ledger.join("ledger.sqlite"))?.execute_batch(sql)?;
        let host = Process::start(&cfg).await?;
        awaited(async {
            while !result.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        host.stop().await?;
        assert_eq!(fs::read_to_string(&result)?.trim(), "ok");
    }
    let files: Vec<_> = fs::read_dir(&copies)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|v| v == "sqlite"))
        .collect();
    assert_eq!(files.len(), 4);
    assert!(files.contains(&plain) && files.contains(&packed));
    assert_eq!(
        files
            .iter()
            .filter(|p| p.to_string_lossy().contains(".needs-newer."))
            .count(),
        1
    );
    for copy in files {
        let fresh = tempfile::tempdir()?;
        let target = setup(fresh.path())?;
        let dir = fresh.path().join("ledger");
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        fs::copy(&copy, dir.join("ledger.sqlite"))?;
        let out = Command::new(BIN).arg("--restore").arg(target).output()?;
        if copy.to_string_lossy().contains(".needs-newer.") {
            assert!(!out.status.success());
            assert!(String::from_utf8_lossy(&out.stderr).contains("newer Matrix release"));
            let witness = fresh.path().join("witness");
            assert!(!witness.exists());
            let reader = Journal::restore_checked(&dir, &witness, |db| {
                let id: i64 = db.query_row("SELECT id FROM service_new_queue", [], |r| r.get(0))?;
                ensure!(id == 23);
                Ok(())
            })?;
            assert!(reader.needs_review());
            continue;
        }
        ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(Journal::open(&dir, &fresh.path().join("witness"))?.needs_review());
    }
    Ok(())
}

#[tokio::test]
async fn local_backup_on_start_and_request() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg = setup(temp.path())?;
    let outbox = tempfile::tempdir()?;
    let copies = outbox.path().join("copies");
    fs::create_dir(&copies)?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data["backup"] = json!(copies);
    fs::write(&cfg, data.to_string())?;
    ensure!(
        Command::new(BIN)
            .arg("--init")
            .arg(&cfg)
            .status()?
            .success()
    );
    let host = Process::start(&cfg).await?;
    async fn next(host: &Process, previous: u64) -> Result<u64> {
        awaited(async {
            loop {
                if let Some(ms) = host.health().await?["last_backup_ms"]
                    .as_u64()
                    .filter(|v| *v > previous)
                {
                    return Ok(ms);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
    }
    let first = next(&host, 0).await?;
    ensure!(
        Command::new("kill")
            .arg("-USR1")
            .arg(host.child.id().unwrap().to_string())
            .status()?
            .success()
    );
    next(&host, first).await?;
    assert!(fs::read_dir(copies)?.count() >= 2);
    host.stop().await
}

#[tokio::test]
async fn only_verified_callers_read_data_and_admin_names_are_separate() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg = setup(temp.path())?;
    ensure!(
        Command::new(BIN)
            .arg("--init")
            .arg(&cfg)
            .status()?
            .success()
    );
    let host = Process::start(&cfg).await?;
    for path in ["/healthz", "/", "/app.js", "/app.css"] {
        assert_eq!(host.http(path, None).await?.0, 200, "{path}");
    }
    for path in [
        "/v1/commands",
        "/v1/commands/",
        "/v1/other",
        "/auth/other",
        "/unknown",
    ] {
        assert_eq!(host.http(path, Some("{}")).await?.0, 401, "{path}");
    }
    let headers = |token: String| format!("Authorization: Bearer {token}\r\n");
    let cli = headers(admin(&cfg, "issue", "host", "n-same").await?);
    let session = headers(admin(&cfg, "issue", "session", "n-same").await?);
    assert!(
        admin(&cfg, "issue", "session", "host:n-same")
            .await
            .is_err()
    );
    for auth in [&cli, &session] {
        assert_eq!(host.request("/v1/commands", Some("{}"), auth).await?.0, 422);
        assert_eq!(
            host.request(
                "/v1/commands",
                Some("{}"),
                &format!("{auth}Origin: https://wrong.invalid\r\n")
            )
            .await?
            .0,
            403
        );
    }
    // A stranger is refused after 64 KiB, long before the announced end.
    for path in ["/v1/drafts/library/mutations", "/v1/folders", "/v1/trash"] {
        let mut stream = TcpStream::connect(host.addr).await?;
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: {NAME}\r\nContent-Length: 900000\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(&[b'x'; 65537]).await?;
        let mut status = [0; 12];
        within(
            Duration::from_secs(2),
            "refused before the 3 s that a stranger's body may take",
            stream.read_exact(&mut status),
        )
        .await?;
        assert_eq!(&status, b"HTTP/1.1 401", "{path}");
    }
    let large = "x".repeat(70_000);
    let (status, _) = host.request("/v1/commands", Some(&large), &cli).await?;
    assert!(![401, 413].contains(&status), "{status}");
    admin(&cfg, "revoke", "host", "n-same").await?;
    assert_eq!(host.request("/v1/commands", Some("{}"), &cli).await?.0, 401);
    assert_eq!(
        host.request("/v1/commands", Some("{}"), &session).await?.0,
        422
    );
    admin(&cfg, "revoke", "session", "n-same").await?;
    assert_eq!(
        host.request("/v1/commands", Some("{}"), &session).await?.0,
        401
    );
    host.stop().await
}

#[tokio::test]
async fn even_the_owning_agent_cannot_resume_or_approve() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg = setup(temp.path())?;
    let settings = Config::read(&cfg)?;
    service::host::initialize(&settings).await?;
    let db = Journal::open(&settings.ledger, &settings.witness)?;
    service::join::Joined::install_events(&db)?;
    let digest = Directory::read(&temp.path().join("provider"))?
        .digest()
        .to_owned();
    // Both principals own a session. An unknown-session refusal would prove nothing.
    db.write_with(|tx|{
        for (session,owner) in [("n-cli","host:n-same"),("n-agent","n-same")] {
            let registration=json!({"owner":{"Agent":owner},"provider":"fixture","digest":digest,"creation":"setup"});
            tx.execute("INSERT INTO service_sessions VALUES(?1,?2)", (session,serde_json::to_vec(&registration)?))?;
        }
        Ok(())
    })?;
    drop(db);
    let host = Process::start(&cfg).await?;
    for (kind, session) in [("host", "n-cli"), ("session", "n-agent")] {
        let token = admin(&cfg, "issue", kind, "n-same").await?;
        let header = format!("Authorization: Bearer {token}\r\n");
        for command in [
            json!({"tag":"resume","operation":"resume","session":session}),
            json!({"tag":"approve","operation":"approve","session":session,"epoch":1,"sequence":1,"request":"req","option":"yes"}),
        ] {
            let (status, body) = host
                .request("/v1/commands", Some(&command.to_string()), &header)
                .await?;
            assert_eq!(status, 409);
            assert_eq!(
                serde_json::from_str::<Value>(&body)?["rule"],
                "not accepted: person required"
            );
        }
    }
    host.stop().await
}

#[test]
fn copies_are_required() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg = setup(temp.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    data.as_object_mut().unwrap().remove("backup");
    fs::write(&cfg, data.to_string())?;
    assert!(Config::read(&cfg).is_err());
    Ok(())
}

#[test]
fn listen_only_on_loopback() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg = setup(temp.path())?;
    let mut data: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    for bind in ["0.0.0.0:0", "[::]:0", "192.0.2.1:0", "[::1]:0"] {
        data["listen"] = json!(bind);
        fs::write(&cfg, data.to_string())?;
        assert_eq!(Config::read(&cfg).is_ok(), bind == "[::1]:0");
    }
    Ok(())
}

async fn fresh(root: &Path) -> Result<Process> {
    let cfg = setup(root)?;
    service::host::initialize(&Config::read(&cfg)?).await?;
    Process::start(&cfg).await
}

#[tokio::test]
async fn removal_never_reopens_a_spent_token() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let host = fresh(root).await?;
    let body=json!({"token":TOKEN,"public_key":keypair(&root.join("key"))?,"encryption_public_key":STANDARD.encode([7;32])}).to_string();
    let path = "/api/machine/enroll";
    assert_eq!(host.http(path, Some(&body)).await?.0, 200);
    fs::write(root.join("witness.machines"), "{}")?;
    host.stop().await?;
    let next = Process::start(&root.join("settings.json")).await?;
    assert_eq!(next.http(path, Some(&body)).await?.0, 403);
    next.stop().await
}

async fn partial(host: &Process) -> Result<TcpStream> {
    let mut stream = TcpStream::connect(host.addr).await?;
    stream.write_all(format!("POST /api/machine/enroll HTTP/1.1\r\nHost: {NAME}\r\nContent-Length: 99\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n").as_bytes()).await?;
    let mut response = [0; 25];
    awaited(stream.read_exact(&mut response)).await?;
    assert_eq!(&response, b"HTTP/1.1 100 Continue\r\n\r\n");
    stream.write_all(b"{").await?;
    Ok(stream)
}

#[tokio::test]
async fn stop_with_an_incomplete_request() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let host = fresh(temp.path()).await?;
    let _body = partial(&host).await?;
    let mut head = TcpStream::connect(host.addr).await?;
    head.write_all(b"GET /healthz HTTP/1.1\r\nHost: ").await?;
    host.stop().await
}

const CLOCK_CONFIG: &str = "SILENT_MACHINE_TEST_CONFIG";
type Clock = tokio::sync::Mutex<(tokio::process::ChildStdin, tokio::process::ChildStdout)>;

impl Process {
    // Run the same service in an isolated process with its own Tokio clock.
    // There is one jump, after the challenge, acknowledged before any reply.
    async fn clocked(cfg: &Path) -> Result<Self> {
        let child = tokio::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "silent_machine_has_only_seconds_to_prove_identity",
                "--nocapture",
            ])
            .env(CLOCK_CONFIG, cfg)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut host = Self::listener(cfg, child, true).await?;
        host.clock = Some(tokio::sync::Mutex::new((
            host.child.stdin.take().context("clock input")?,
            host.child.stdout.take().context("clock output")?,
        )));
        Ok(host)
    }

    async fn advance(&self, elapsed: Duration) -> Result<()> {
        let mut clock = self.clock.as_ref().context("test clock")?.lock().await;
        clock.0.write_u64(elapsed.as_millis().try_into()?).await?;
        ensure!(awaited(clock.1.read_u8()).await? == 1);
        Ok(())
    }
}

#[tokio::test]
async fn silent_machine_has_only_seconds_to_prove_identity() -> Result<()> {
    const SKIP: Duration = Duration::from_secs(8);
    if let Some(path) = std::env::var_os(CLOCK_CONFIG) {
        let cfg = Config::read(Path::new(&path))?;
        let skip = async {
            let ms = tokio::task::spawn_blocking(|| {
                let mut bytes = [0; 8];
                std::io::Read::read_exact(&mut std::io::stdin(), &mut bytes)?;
                std::io::Result::Ok(u64::from_be_bytes(bytes))
            })
            .await??;
            tokio::time::pause();
            tokio::time::advance(Duration::from_millis(ms)).await;
            tokio::time::resume();
            std::io::stdout().write_all(&[1])?;
            std::io::stdout().flush()?;
            anyhow::Ok(())
        };
        tokio::try_join!(service::host::serve(cfg), skip)?;
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let cfg = setup(temp.path())?;
    service::host::initialize(&Config::read(&cfg)?).await?;
    let host = Process::clocked(&cfg).await?;
    let (mut socket, _) = challenge(&host).await?;
    let start = tokio::time::Instant::now();
    host.advance(SKIP).await?;
    assert!(matches!(
        tokio::time::timeout_at(start + Duration::from_secs(12) - SKIP, socket.next()).await?,
        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
    ));
    assert!(start.elapsed() + SKIP >= Duration::from_secs(9));
    host.stop().await
}

#[tokio::test]
async fn one_small_hello_frame_before_proof() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let host = fresh(temp.path()).await?;
    let (mut socket, _) = challenge(&host).await?;
    // Length 65536 with no payload. Reject before buffering it.
    socket
        .get_mut()
        .write_all(&[0x81, 0xff, 0, 0, 0, 0, 0, 1, 0, 0])
        .await?;
    let early = "the size is refused from the header, not after the 10 s for a proof";
    let Some(Ok(Message::Close(Some(close)))) =
        within(Duration::from_secs(8), early, socket.next()).await
    else {
        anyhow::bail!("expected a size refusal")
    };
    assert_eq!(u16::from(close.code), 1009);
    assert!(close.reason.contains("65535"));
    let (mut socket, _) = challenge(&host).await?;
    socket
        .get_mut()
        .write_all(&[0x01, 0xfe, 0x01, 0x00])
        .await?;
    closed(&mut socket).await?;
    host.stop().await
}

#[tokio::test]
async fn sign_in_requires_registration_counters_and_the_matching_export() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = setup(temp.path())?;
    let original: Value = serde_json::from_slice(&fs::read(&path)?)?;
    for field in ["account_epoch", "key_generation", "capability_generation"] {
        let mut config = original.clone();
        config["signin"].as_object_mut().unwrap().remove(field);
        fs::write(&path, config.to_string())?;
        assert!(Config::read(&path).is_err(), "{field}");
    }
    for (field, value) in [
        ("issuer", "https://issuer.test"),
        ("issuer", "https://other.test/oauth2/v4"),
        ("client_id", "AgICAgICAgICAgICAgICAg"),
    ] {
        let mut config = original.clone();
        config["signin"][field] = json!(value);
        fs::write(&path, config.to_string())?;
        let settings = Config::read(&path)?;
        assert!(service::host::initialize(&settings).await.is_err());
        assert!(!settings.witness.exists());
    }
    fs::write(&path, original.to_string())?;
    service::host::initialize(&Config::read(&path)?).await
}

#[path = "join/awaited.rs"]
mod awaited;
use awaited::{NEVER, awaited, within};
/// For a loop that asks again and has its own last words.
fn asking() -> impl Iterator<Item = ()> {
    let end = std::time::Instant::now() + NEVER;
    std::iter::from_fn(move || (std::time::Instant::now() < end).then_some(()))
}
#[path = "join/extension_start.rs"]
mod extension_start;
#[path = "join/floor.rs"]
mod floor;
#[path = "join/websocket.rs"]
mod websocket;

#[tokio::test]
#[ignore = "requires the staged session Pack and the previous service with the rollback reader"]
async fn previous_service_reads_every_message() -> Result<()> {
    let binary =
        PathBuf::from(std::env::var_os("ROLLBACK_SERVICE").context("missing rollback binary")?);
    websocket::accounts::way_back(&binary).await
}

#[test]
fn enrollment_requires_a_separate_canonical_service_id() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = setup(root.path())?;
    let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
    cfg.as_object_mut().unwrap().remove("service_id");
    fs::write(&path, cfg.to_string())?;
    assert!(Config::read(&path).is_err(), "missing service_id");
    for id in [
        NAME,
        "",
        "svc-0123456789abcdef0123456789abcde",
        "svc-0123456789abcdef0123456789abcdef0",
        "svc-0123456789abcdef0123456789abcdeF",
        "svc-0123456789abcdef0123456789abcdeg",
        "abc-0123456789abcdef0123456789abcdef",
    ] {
        cfg["service_id"] = json!(id);
        fs::write(&path, cfg.to_string())?;
        assert!(Config::read(&path).is_err(), "{id}");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires ROLLBACK_INSTALL and the staged candidate session Pack"]
async fn rollback_with_projects() -> Result<()> {
    let install = std::env::var_os("ROLLBACK_INSTALL").context("missing previous installation")?;
    websocket::accounts::rollback_projects::check(Path::new(&install)).await
}

#[tokio::test]
async fn static_directory_switch_uses_one_binary() -> Result<()> {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let cfg = setup(root)?;
    ensure!(
        Command::new(BIN)
            .arg("--init")
            .arg(&cfg)
            .status()?
            .success()
    );
    let page = root.join("page");
    let original = root.join("original");
    fs::rename(&page, &original)?;
    symlink(&original, &page)?;
    let host = Process::start(&cfg).await?;
    assert_eq!(host.http("/app.js", None).await?.1, "app.js");
    let gui = root.join("gui");
    let files = [
        ("index.html", "new index"),
        ("assets/main-a1.js", "module"),
        ("assets/theme-b2.css", "styles"),
        ("assets/nested/font-c3.woff2", "font"),
        ("app-icons/v1/icon.png", "icon"),
        ("manifest.webmanifest", "manifest"),
        ("sw.js", "worker"),
        ("shellfmt.wasm", "wasm"),
    ];
    for (path, body) in files {
        let file = gui.join(path);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(file, body)?;
    }
    fs::create_dir(gui.join("v1"))?;
    fs::write(gui.join("v1/other.js"), "private")?;
    fs::write(gui.join("service.json"), "private")?;
    symlink(&gui, root.join("swap"))?;
    fs::rename(root.join("swap"), &page)?;
    assert_eq!(host.http("/", None).await?.1, "index.html");
    host.stop().await?;

    let host = Process::start(&cfg).await?;
    assert_eq!(host.http("/", None).await?.1, "new index");
    for (path, body) in files {
        assert_eq!(
            host.http(&format!("/{path}"), None).await?,
            (200, body.to_owned())
        );
    }
    for path in [
        "/app.js",
        "/service.json",
        "/v1/other.js",
        "/assets/missing.js",
        "/assets/../service.json",
    ] {
        assert_ne!(host.http(path, None).await?.0, 200, "{path}");
    }
    assert_eq!(host.http("/v1/commands", Some("{}")).await?.0, 401);
    fs::remove_file(gui.join("assets/main-a1.js"))?;
    symlink(&cfg, gui.join("assets/main-a1.js"))?;
    assert_eq!(host.http("/assets/main-a1.js", None).await?.0, 404);
    host.stop().await?;

    assert!(Config::read(&cfg).is_err());
    fs::remove_file(&page)?;
    symlink(original, page)?;
    let host = Process::start(&cfg).await?;
    assert_eq!(host.http("/app.css", None).await?.1, "app.css");
    assert_ne!(host.http("/assets/main-a1.js", None).await?.0, 200);
    host.stop().await
}

#[test]
fn r10_exact_origins() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let file = setup(temp.path())?;
    let mut config: Value = serde_json::from_slice(&fs::read(&file)?)?;
    config["additional_origins"] = json!(["https://second.test:8443"]);
    fs::write(&file, config.to_string())?;
    Config::read(&file)?;
    for invalid in [
        "http://other.test",
        "https://*.test",
        "https://other.test/",
        "https://other.test#x",
        "https://user@other.test",
        "https://second.test:8443",
        &format!("https://{NAME}"),
    ] {
        config["additional_origins"] = json!(["https://second.test:8443", invalid]);
        fs::write(&file, config.to_string())?;
        assert!(Config::read(&file).is_err(), "{invalid}");
    }
    Ok(())
}

#[tokio::test]
async fn r10_public_names() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let file = setup(temp.path())?;
    let mut config: Value = serde_json::from_slice(&fs::read(&file)?)?;
    config["additional_origins"] = json!(["https://second.test:8443"]);
    fs::write(&file, config.to_string())?;
    service::host::initialize(&Config::read(&file)?).await?;
    let host = Process::start(&file).await?;
    for (name, status) in [
        (NAME, 401),
        ("second.test:8443", 401),
        ("second.test", 421),
        ("third.test", 421),
    ] {
        assert_eq!(host.request_at(name, "/v1/me", None, "").await?.0, status);
    }
    host.stop().await
}

#[tokio::test]
async fn a_place_changes_nothing_until_it_is_named() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let file = setup(temp.path())?;
    let mut config: Value = serde_json::from_slice(&fs::read(&file)?)?;
    let near = format!("https://gz.{NAME}");
    for bad in [
        "https://gz.other.test".to_owned(),
        format!("https://{NAME}"),
        format!("{near}/"),
    ] {
        config["place_origin"] = json!(bad);
        fs::write(&file, config.to_string())?;
        assert!(Config::read(&file).is_err(), "{bad}");
    }
    config.as_object_mut().unwrap().remove("place_origin");
    fs::write(&file, config.to_string())?;
    service::host::initialize(&Config::read(&file)?).await?;
    let person = json!({"issuer":config["signin"]["issuer"],"subject":config["signin"]["owner"],"expires":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs()+30});
    let people = PathBuf::from(config["signin"]["state_dir"].as_str().context("state")?);
    fs::create_dir_all(people.join("persons"))?;
    fs::write(
        people
            .join("persons")
            .join(format!("{:x}", Sha256::digest(b"synthetic"))),
        person.to_string(),
    )?;
    let browser = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
    let head = |text: &str, name: &str| {
        let found = text.lines().find_map(|l| l.strip_prefix(name));
        found.map(str::to_owned)
    };
    let (mut pages, mut tags) = (vec![], vec![]);
    for named in [false, true] {
        if named {
            config["place_origin"] = json!(near);
            fs::write(&file, config.to_string())?;
        }
        let host = Process::start(&file).await?;
        let ask = async |method: &str, path: &str, headers: &str| {
            host.raw(method, NAME, path, None, headers).await
        };
        let page = ask("GET", "/", "").await?;
        let list = ask("GET", "/v1/projects", &browser).await?;
        assert!(list.starts_with("HTTP/1.1 200"), "{list}");
        assert_eq!(list.contains("place_v1"), named);
        assert_eq!(list.contains(&near), named);
        assert_eq!(page.contains(&near), named);
        let enter = ask("POST", "/v1/place", &browser).await?;
        let unknown = ask("POST", "/v1/nothing-like-it", &browser).await?;
        if named {
            assert!(enter.starts_with("HTTP/1.1 204"), "{enter}");
            let cookie = head(&enter, "set-cookie: ").context("no cookie")?;
            assert!(
                cookie.starts_with(&format!("__Secure-place=synthetic; Domain={NAME}; ")),
                "{cookie}"
            );
        } else {
            let plain = |text: &str| {
                let dated = head(text, "date: ").unwrap_or_default();
                text.replace(&dated, "")
            };
            assert_eq!(plain(&enter), plain(&unknown));
        }
        // A page that the browser kept is sent again only when the place came.
        tags.push(head(&page, "etag: ").context("no mark")?);
        let held = format!("If-None-Match: {}\r\n", tags[0]);
        let again = ask("GET", "/", &held).await?;
        let status = if named {
            "HTTP/1.1 200"
        } else {
            "HTTP/1.1 304"
        };
        assert!(again.starts_with(status), "{again}");
        let (_, body) = page.split_once("\r\n\r\n").context("HTTP")?;
        pages.push(body.to_owned());
        host.stop().await?;
    }
    assert_eq!(pages[0], pages[1]);
    assert_ne!(tags[0], tags[1]);
    Ok(())
}

#[tokio::test]
async fn component_selection_precedes_recovery_and_survives_boot() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let initial = fresh(root).await?;
    assert!(!root.join("component.sock").exists());
    initial.stop().await?;
    let cfg = root.join("settings.json");
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    let updates = root.join("updates");
    settings["component_updates"] = json!(updates);
    fs::write(&cfg, settings.to_string())?;
    let page = "a".repeat(64);
    let pack = "b".repeat(64);
    let site = updates.join(&page).join("payload");
    let plugin = updates.join(&pack).join("payload");
    fs::create_dir_all(&site)?;
    fs::create_dir_all(&plugin)?;
    fs::create_dir_all(updates.join("chunks/assets"))?;
    fs::write(updates.join("chunks/assets/prior.js"), "prior")?;
    fs::write(updates.join("chunks/assets/empty-004.js"), "")?;
    for name in ["index.html", "app.css", "app.js"] {
        fs::write(site.join(name), "selected")?;
    }
    let manifest = fs::read_to_string(root.join("session/manifest.json"))?;
    fs::write(
        plugin.join("manifest.json"),
        manifest.replace("\"version\":\"1\"", "\"version\":\"2\""),
    )?;
    fs::copy(root.join("session/index.js"), plugin.join("index.js"))?;
    let base = format!(
        "{:x}",
        Sha256::digest(root.join("page").as_os_str().as_encoded_bytes())
    );
    let saved = updates.join(format!("{base}.json"));
    let mut choice = json!({"page":page,"pack":pack,"operation":pack,"digest":Directory::read(&plugin)?.digest()});
    fs::write(&saved, choice.to_string())?;
    let running = Process::start(&cfg).await?;
    assert_eq!(running.request("/", None, "").await?.1, "selected");
    assert_eq!(
        running.request("/assets/prior.js", None, "").await?.1,
        "prior"
    );
    running.stop().await?;
    choice["digest"] = json!("0".repeat(64));
    fs::write(&saved, choice.to_string())?;
    assert!(
        Process::start(&cfg).await.is_err(),
        "must not fall back to running the original Pack"
    );
    Ok(())
}

#[tokio::test]
async fn v1_browser_sign_in_through_service() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let cfg = setup(temp.path())?;
    service::host::initialize(&Config::read(&cfg)?).await?;
    let status = Command::new("node")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/signin.mjs"))
        .arg(BIN)
        .arg(cfg)
        .current_dir(temp.path())
        .status()?;
    ensure!(status.success(), "local sign-in fixture failed");
    Ok(())
}
