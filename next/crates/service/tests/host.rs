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

#[path = "../../archive-export/tests/common/mod.rs"]
mod earlier;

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
    let config = root.join("config");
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
    child: tokio::process::Child,
    addr: SocketAddr,
}
impl Process {
    async fn start(config: &Path) -> Result<Self> {
        Self::start_with(config, Path::new(BIN)).await
    }
    async fn start_with(config: &Path, binary: &Path) -> Result<Self> {
        let mut child = tokio::process::Command::new(binary)
            .arg("--config")
            .arg(config)
            .kill_on_drop(true)
            .stdout(Stdio::piped())
            .spawn()?;
        let addr = timeout(
            Duration::from_secs(15),
            BufReader::new(child.stdout.take().unwrap())
                .lines()
                .next_line(),
        )
        .await??
        .context("no listener")?
        .parse()?;
        Ok(Self { child, addr })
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
        let mut stream = TcpStream::connect(self.addr).await?;
        let method = if body.is_some() { "POST" } else { "GET" };
        let body = body.unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await?;
        let mut text = String::new();
        timeout(Duration::from_secs(5), stream.read_to_string(&mut text)).await??;
        let (head, body) = text.split_once("\r\n\r\n").context("HTTP")?;
        Ok((head[9..12].parse()?, body.to_owned()))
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
        ensure!(
            timeout(Duration::from_secs(15), self.child.wait())
                .await??
                .success(),
            "unclean exit"
        );
        Ok(())
    }
}
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
async fn read(socket: &mut Socket) -> Result<Value> {
    let text = timeout(Duration::from_secs(4), socket.next())
        .await?
        .context("closed")??;
    let frame: Value = serde_json::from_str(text.to_text()?)?;
    if frame["type"] == "command" {
        assert!(matches!(
            frame["command"]["command"].as_str(),
            Some(
                "begin_native_login"
                    | "query_native_profile"
                    | "cancel_login_request"
                    | "adapter_request"
            )
        ));
    }
    assert_ne!(frame["frame"]["command"]["command"], "stop_session");
    Ok(frame)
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
    let (mut socket, challenge) = challenge(process).await?;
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
        tokio::time::sleep(Duration::from_millis(2100)).await;
        let ahead = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis()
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
    timeout(Duration::from_secs(3), async {
        while !process.health().await?["machine_away_since_ms"]["fixture"].is_null() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    Ok(socket)
}
async fn closed(socket: &mut Socket) -> Result<()> {
    assert!(matches!(
        timeout(Duration::from_secs(3), socket.next()).await?,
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
    let second = Process::start(&cfg).await?;
    assert!(second.health().await?["last_backup_ms"].as_u64().unwrap() >= backup);
    assert_eq!(second.http(path, Some(&body)).await?.0, 403);
    let mut full = prove(&second, &key, &encryption, true).await?;
    assert_eq!(read(&mut full).await?["type"], "welcome");
    let mut a = online(&second, &key, &encryption).await?;
    closed(&mut dial(&second, &other, &encryption).await?).await?;
    closed(&mut dial(&second, &key, &STANDARD.encode([2; 32])).await?).await?;
    a.send(Message::Ping(b"still here".to_vec().into())).await?;
    assert_eq!(
        timeout(Duration::from_secs(2), a.next())
            .await?
            .context("live socket cut")??,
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
        timeout(Duration::from_secs(5), async {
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
        .await?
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
    let next = Process::start(&root.join("config")).await?;
    assert_eq!(next.http(path, Some(&body)).await?.0, 403);
    next.stop().await
}

async fn partial(host: &Process) -> Result<TcpStream> {
    let mut stream = TcpStream::connect(host.addr).await?;
    stream.write_all(format!("POST /api/machine/enroll HTTP/1.1\r\nHost: {NAME}\r\nContent-Length: 99\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n").as_bytes()).await?;
    let mut response = [0; 25];
    timeout(Duration::from_secs(2), stream.read_exact(&mut response)).await??;
    assert_eq!(&response, b"HTTP/1.1 100 Continue\r\n\r\n");
    stream.write_all(b"{").await?;
    Ok(stream)
}

#[tokio::test]
async fn incomplete_body_times_out() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let host = fresh(temp.path()).await?;
    let mut stream = partial(&host).await?;
    let mut text = String::new();
    let start = tokio::time::Instant::now();
    timeout(Duration::from_secs(35), stream.read_to_string(&mut text)).await??;
    assert!(start.elapsed() >= Duration::from_secs(29));
    assert!(text.starts_with("HTTP/1.1 408"), "{text}");
    host.stop().await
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

#[tokio::test]
async fn silent_machine_has_only_seconds_to_prove_identity() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let host = fresh(temp.path()).await?;
    let (mut socket, _) = challenge(&host).await?;
    let start = tokio::time::Instant::now();
    assert!(matches!(
        timeout(Duration::from_secs(12), socket.next()).await?,
        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
    ));
    assert!(start.elapsed() >= Duration::from_secs(9));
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
    let Some(Ok(Message::Close(Some(close)))) =
        timeout(Duration::from_secs(1), socket.next()).await?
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
    timeout(Duration::from_secs(1), closed(&mut socket)).await??;
    host.stop().await
}

#[tokio::test]
async fn incomplete_headers_time_out() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let host = fresh(temp.path()).await?;
    let mut head = TcpStream::connect(host.addr).await?;
    head.write_all(b"GET /healthz HTTP/1.1\r\nHost: ").await?;
    let mut reply = String::new();
    let start = tokio::time::Instant::now();
    timeout(Duration::from_secs(80), head.read_to_string(&mut reply)).await??;
    assert!(start.elapsed() >= Duration::from_secs(74));
    assert!(!reply.contains("200 OK"));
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

/// Exported by the real exporter from an imitated earlier server.
async fn archived(folder: &Path) -> Result<earlier::Fake> {
    let (name, bytes) = earlier::picture(b"synthetic");
    let mut talk = earlier::session("sess-a", 150);
    let link = format!("/api/artifacts/{name}");
    talk.events.push(earlier::text_event(
        "sess-a",
        900,
        "agent_message_chunk",
        &link,
    ));
    (talk.waiting, talk.unsent) = (vec![json!({})], 2);
    let mut trash = earlier::session("sess-trash", 1);
    trash.row["trashed_at_ms"] = json!(1);
    let fake = earlier::Fake::start(vec![talk, earlier::session("sess-b", 0), trash]).await;
    fake.inner.lock().unwrap().attachments.insert(name, bytes);
    renew(&fake, folder).await?;
    Ok(fake)
}

async fn renew(fake: &earlier::Fake, folder: &Path) -> Result<()> {
    let login = archive_export::Credential::read(&fake.login(folder, 600_000))?;
    let slow = Duration::from_secs(5);
    let mut old = archive_export::Old::new(fake.address, login, Duration::from_millis(1), slow)?;
    let options = archive_export::Options {
        archive: folder.join("archive"),
        keep_free: 0,
        fresh: false,
        accept_removed: false,
        allow_unreadable: Default::default(),
        try_gap: Duration::ZERO,
    };
    archive_export::export(&mut old, &options).await?;
    Ok(())
}

/// A browser session in the sign-in library's format on disk.
fn signed_in(root: &Path) -> Result<String> {
    let persons = root.join("auth/persons");
    fs::create_dir_all(&persons)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let person = json!({"issuer":"https://issuer.test/oauth2/v4","subject":"person","expires":now.as_secs()+300});
    fs::write(
        persons.join(format!("{:x}", Sha256::digest(b"synthetic"))),
        person.to_string(),
    )?;
    Ok("Cookie: __Host-session=synthetic\r\n".into())
}

#[tokio::test]
async fn r11_serves_the_archive_to_people_only() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let file = setup(root)?;
    let folder = tempfile::tempdir()?;
    let fake = archived(folder.path()).await?;
    let path = folder.path().join("archive");
    let mut config: Value = serde_json::from_slice(&fs::read(&file)?)?;
    service::host::initialize(&Config::read(&file)?).await?;

    // Without the field, as in every earlier configuration, there is no route.
    let host = Process::start(&file).await?;
    let person = signed_in(root)?;
    assert_eq!(host.request("/v1/me", None, &person).await?.0, 200);
    assert_eq!(host.request("/v1/archive", None, &person).await?.0, 404);
    host.stop().await?;

    config["archive"] = json!(path);
    fs::write(&file, config.to_string())?;
    let host = Process::start(&file).await?;
    let get = async |path: &str| -> Result<(u16, Value)> {
        let (status, body) = host.request(path, None, &person).await?;
        Ok((status, serde_json::from_str(&body).unwrap_or(json!(body))))
    };
    let name = earlier::picture(b"synthetic").0;
    let picture = format!("/v1/archive/attachments/{name}");
    let routes = [
        "/v1/archive",
        "/v1/archive/sess-a",
        "/v1/archive/sess-a/about",
        &picture,
    ];
    let mut agents = Vec::new();
    for kind in ["host", "session"] {
        let token = admin(&file, "issue", kind, "n-same").await?;
        agents.push(format!("Authorization: Bearer {token}\r\n"));
    }
    for route in routes {
        assert_eq!(get(route).await?.0, 200, "{route}");
        assert_eq!(host.request(route, None, "").await?.0, 401, "{route}");
        for agent in &agents {
            assert_eq!(host.request(route, None, agent).await?.0, 403, "{route}");
        }
        // Read-only.
        let origin = format!("{person}Origin: https://{NAME}\r\n");
        assert_eq!(host.request(route, Some("{}"), &origin).await?.0, 405);
    }
    let list = get("/v1/archive").await?.1;
    assert_eq!(list["sessions"][0]["title"], "title sess-a");
    assert_eq!(list["sessions"].as_array().unwrap().len(), 2);
    let note = "not copied: 1 waiting and 2 unsent texts";
    assert_eq!(list["sessions"][0]["archive_notes"], json!([note]));
    let about = get("/v1/archive/sess-a/about").await?.1;
    assert_eq!(about["notes"], json!([note]));
    assert_eq!(
        list["left_out"],
        json!([{"id":"sess-trash","reason":"trashed","listed":true}])
    );
    let rest = get("/v1/archive?after=sess-a").await?.1;
    assert_eq!(rest["sessions"][0]["id"], "sess-b");
    let newest = get("/v1/archive/sess-a").await?.1;
    assert_eq!(
        (&newest["first"], &newest["last"]),
        (&json!(3), &json!(900))
    );
    assert_eq!(newest["events"].as_array().unwrap().len(), 64);
    let older = format!("/v1/archive/sess-a?before={}", newest["events"][0]["seq"]);
    assert_eq!(get(&older).await?.1["events"].as_array().unwrap().len(), 64);
    let empty = json!({"events":[],"first":0,"last":0});
    assert_eq!(get("/v1/archive/sess-b").await?.1, empty);
    assert_eq!(host.request(&picture, None, &person).await?.1, "synthetic");
    for (route, status) in [
        ("/v1/archive/sess-trash", 404),
        ("/v1/archive/..%2Fmanifest.json", 404),
        ("/v1/archive/attachments/..%2F..%2Fmanifest.json", 404),
        ("/v1/archive/attachments/%2Fetc%2Fpasswd", 404),
        ("/v1/archive/%2e%2e/%2e%2e/etc/passwd", 404),
        ("/v1/archive?after=sess-x", 404),
        ("/v1/archive/sess-a?hop=sess-b", 404),
        ("/v1/archive/sess-a?child=x", 404),
        ("/v1/archive/sess-a?hop=a&child=b", 422),
        ("/v1/archive/sess-a?before=x", 400),
        ("/v1/archive/sess-a?other=1", 400),
    ] {
        assert_eq!(get(route).await?.0, status, "{route}");
    }

    // The same command that compares a real service.
    let served = archive_export::Served {
        url: format!("http://{}", host.addr).parse()?,
        host: Some(NAME.into()),
        cookie: "synthetic".into(),
    };
    let report = archive_export::compare(&path, None, Some(&served), 20).await?;
    assert!(report.differences.is_empty(), "{report:?}");
    assert_eq!(report.served, report.export);

    // The next export is served without a restart.
    let more = earlier::text_event("sess-b", 5, "agent_message_chunk", "later");
    fake.inner
        .lock()
        .unwrap()
        .session("sess-b")
        .events
        .push(more);
    renew(&fake, folder.path()).await?;
    assert_eq!(get("/v1/archive/sess-b").await?.1["last"], 5);

    // Damage is refused with a reason, never served in part.
    let manifest: Value = serde_json::from_slice(&fs::read(path.join("manifest.json"))?)?;
    let object = manifest["attachments"][&name].as_str().unwrap();
    let object = path.join("objects").join(&object[..2]).join(object);
    fs::write(&object, "synthetiC")?;
    let (status, body) = get(&picture).await?;
    assert_eq!(status, 503);
    assert!(body["reason"].as_str().unwrap().starts_with("damaged"));
    fs::rename(path.join("manifest.json"), path.join("aside"))?;
    let (status, body) = get("/v1/archive").await?;
    assert_eq!(status, 503);
    let reason = "incomplete archive: no export has finished";
    assert_eq!(body["reason"], reason);
    assert_eq!(get("/v1/me").await?.0, 200);
    host.stop().await
}

#[test]
fn r11_archive_is_never_in_the_page_directory() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let file = setup(temp.path())?;
    let mut config: Value = serde_json::from_slice(&fs::read(&file)?)?;
    let page = temp.path().join("page");
    for (archive, good) in [
        (temp.path().join("old"), true),
        (page.join("old"), false),
        (page, false),
        (temp.path().to_owned(), false),
        (PathBuf::from("old"), false),
    ] {
        config["archive"] = json!(archive);
        fs::write(&file, config.to_string())?;
        assert_eq!(Config::read(&file).is_ok(), good, "{archive:?}");
    }
    Ok(())
}

#[tokio::test]
async fn r11_attachments_cannot_act_as_a_page() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let file = setup(temp.path())?;
    let folder = tempfile::tempdir()?;
    // Bytes that a browser would run if it could choose the type itself.
    let page = b"<html><script>alert(1)</script></html>";
    let hash = earlier::picture(page).0.replace(".png", "");
    let kinds = [
        ("png", "image/png"),
        ("jpg", "image/jpeg"),
        ("webp", "image/webp"),
        ("gif", "image/gif"),
        ("avif", "image/avif"),
    ];
    let mut talk = earlier::session("sess-a", 1);
    for (at, (ending, _)) in kinds.iter().enumerate() {
        let link = format!("/api/artifacts/{hash}.{ending}");
        let event = earlier::text_event("sess-a", 90 + at as u64, "agent_message_chunk", &link);
        talk.events.push(event);
    }
    let fake = earlier::Fake::start(vec![talk]).await;
    for (ending, _) in kinds {
        let mut inner = fake.inner.lock().unwrap();
        let name = format!("{hash}.{ending}");
        inner.attachments.insert(name, page.to_vec());
    }
    renew(&fake, folder.path()).await?;
    let mut config: Value = serde_json::from_slice(&fs::read(&file)?)?;
    config["archive"] = json!(folder.path().join("archive"));
    fs::write(&file, config.to_string())?;
    service::host::initialize(&Config::read(&file)?).await?;
    let person = signed_in(temp.path())?;
    let host = Process::start(&file).await?;
    for (ending, kind) in kinds {
        let request = format!(
            "GET /v1/archive/attachments/{hash}.{ending} HTTP/1.1\r\nHost: {NAME}\r\n{person}Connection: close\r\n\r\n"
        );
        let mut stream = TcpStream::connect(host.addr).await?;
        stream.write_all(request.as_bytes()).await?;
        let mut text = String::new();
        timeout(Duration::from_secs(5), stream.read_to_string(&mut text)).await??;
        let head = text.split("\r\n\r\n").next().unwrap().to_ascii_lowercase();
        assert!(head.starts_with("http/1.1 200"), "{head}");
        for header in [
            &format!("content-type: {kind}"),
            "x-content-type-options: nosniff",
            "content-security-policy: default-src 'none'; sandbox",
            "cache-control: private, no-store",
        ] {
            let count = head.lines().filter(|line| line == &header).count();
            assert_eq!(count, 1, "{ending} {header}: {head}");
            let name = header.split_once(':').unwrap().0;
            let all = head.lines().filter(|line| line.starts_with(name)).count();
            assert_eq!(all, 1, "{ending} {name}: {head}");
        }
    }
    host.stop().await
}
