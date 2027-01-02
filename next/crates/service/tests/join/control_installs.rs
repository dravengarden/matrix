// A session asks for an extension, a person decides, and the Machine gets it once.
use super::*;
use machine_wire::{InstallStep, InstallTargetQuery};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const PATH: &str = "/v1/extension-requests";

fn digest<T: serde::Serialize>(v: &T) -> Result<String> {
    Ok(format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(v)?)
    ))
}

/// The extensions of the Machine.
#[derive(Default)]
pub struct Extensions {
    files: BTreeMap<String, String>,
    /// Something else was installed in this place meanwhile.
    changed: bool,
    /// An extension that is there already, and its artifact.
    has: Option<(String, String)>,
    /// The Machine installs and its answer is lost.
    silent: bool,
    /// The Machine never heard of the first one, and says nothing about it.
    deaf: Option<String>,
    installed: Vec<String>,
    read: usize,
}

impl Extensions {
    /// The answer to a command about extensions. Null says nothing.
    pub fn answer(&mut self, c: &Value) -> Result<Option<Value>> {
        // Only the test that has a file to offer installs something.
        if self.files.is_empty() {
            return Ok(None);
        }
        let id = &c["request_id"];
        let revision = format!("installation-{}", "a".repeat(64));
        let name = c["command"].as_str().unwrap_or_default();
        Ok(Some(match name {
            "adapter_request" if c["payload"]["type"] == "file" => {
                let path = c["payload"]["path"].as_str().unwrap_or_default();
                let text = self.files.get(path).context("no file")?;
                json!({"event":"adapter_response","request_id":id,"accepted":true,
                    "payload":{"size":text.len(),"revision":"r","text":text}})
            }
            "observe_plugin_installation" => {
                let query: InstallTargetQuery = serde_json::from_value(c["query"].clone())?;
                let has = self.has.as_ref().filter(|(id, _)| *id == query.plugin_id);
                let target = if let Some((_, artifact)) = has {
                    json!({"state":"installed","revision":revision,"generation_digest":artifact})
                } else if self.changed {
                    json!({"state":"removed","revision":revision})
                } else {
                    json!({"state":"vacant"})
                };
                json!({"event":"plugin_installation_target","request_id":id,"observation":{
                    "state":"observed","query_digest":digest(&query)?,"admission_enabled":true,"target":target}})
            }
            "install_plugin_step" | "query_plugin_install_step" => {
                let step: InstallStep = serde_json::from_value(c["step"].clone())?;
                if name == "install_plugin_step" {
                    self.installed.push(step.plugin_id.clone());
                    if self.deaf.as_deref() == Some("") {
                        self.deaf = Some(step.operation_id.clone());
                    }
                    if self.silent {
                        return Ok(Some(Value::Null));
                    }
                } else {
                    self.read += 1;
                }
                if self.deaf.as_ref() == Some(&step.operation_id) {
                    return Ok(Some(Value::Null));
                }
                let receipt = json!({"step":step,"request_digest":digest(&step)?,
                    "outcome":{"state":"applied","revision":revision}});
                json!({"event":"plugin_installation_step","request_id":id,"observation":{
                    "admission_enabled":true,"result":{"state":"found","receipt":receipt}}})
            }
            _ => return Ok(None),
        }))
    }
}

/// Where the person signs in: a local program that is the issuer.
struct Issuer {
    at: SocketAddr,
    _child: tokio::process::Child,
}

impl Issuer {
    /// Changes the settings, so that the service asks this issuer.
    async fn start(root: &Path, cfg: &Path) -> Result<Self> {
        let _busy = clock::Clock::current().busy();
        // Its files have the names of the files of the Machine.
        let own = root.join("issuer");
        fs::create_dir(&own)?;
        let mut child = tokio::process::Command::new("node")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/signin.mjs"))
            .args([Path::new(BIN), cfg, Path::new("serve")])
            .current_dir(own)
            .kill_on_drop(true)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        let mut line = String::new();
        BufReader::new(child.stdout.as_mut().context("output")?)
            .read_line(&mut line)
            .await?;
        let at = line.trim().parse().context("no issuer")?;
        let settings: Value = serde_json::from_slice(&fs::read(cfg)?)?;
        let state = settings["signin"]["state_dir"].as_str().context("state")?;
        signin::simulated::answer(
            Path::new(state),
            Box::new(move |request| {
                Box::pin(async move { asked(at, request).await.map_err(std::io::Error::other) })
            }),
        );
        Ok(Self { at, _child: child })
    }
    /// The cookie of a browser that signs in now.
    async fn sign_in(&self, host: &Process) -> Result<String> {
        let _busy = clock::Clock::current().busy();
        let now = clock::wall()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        self.state(now).await?;
        // Each from a device of its own, which has a limit of its own.
        let device = format!("X-Forwarded-For: {now}\r\n");
        let pending = cookie(&get(host, "/auth/sign-in", &device).await?)?;
        let state = self.state(now).await?;
        let back = format!(
            "/auth/callback?state={state}&code=local&iss=https%3A%2F%2Fcardea.stormbird.xyz%2Foidc%2Fv1"
        );
        cookie(&get(host, &back, &format!("Cookie: {pending}\r\n")).await?)
    }
    /// Tells it the time, and reads the state of the sign-in that began last.
    async fn state(&self, now: u64) -> Result<String> {
        let to = stand::Address::Socket(self.at);
        Ok(exchange(to, &format!("GET /{now}"), "", "").await?.1)
    }
}

/// What the service asks the issuer. That is a real program, so time stands
/// still until it has answered.
async fn asked(
    at: SocketAddr,
    request: axum::http::Request<Vec<u8>>,
) -> Result<axum::http::Response<Vec<u8>>> {
    let _busy = clock::Clock::current().busy();
    let what = format!("{} {}", request.method(), request.uri().path());
    let body = std::str::from_utf8(request.body())?;
    let (head, body) = exchange(stand::Address::Socket(at), &what, "", body).await?;
    Ok(axum::http::Response::builder()
        .status(&head[9..12])
        .header("content-type", "application/json; charset=utf-8")
        .body(body.into_bytes())?)
}

async fn get(host: &Process, path: &str, headers: &str) -> Result<String> {
    Ok(
        exchange(host.address(), &format!("GET {path}"), headers, "")
            .await?
            .0,
    )
}

fn cookie(head: &str) -> Result<String> {
    let set = head
        .lines()
        .find_map(|l| l.strip_prefix("set-cookie: "))
        .with_context(|| format!("no cookie: {head}"))?;
    Ok(set.split(';').next().unwrap_or_default().to_owned())
}

fn browser(cookie: &str) -> String {
    format!("Origin: https://{NAME}\r\nCookie: {cookie}\r\n")
}

impl Rig {
    /// The Machine is back and says that it can take extensions.
    async fn managed(&mut self, alive: &[&str]) -> Result<()> {
        let roots = ["/", "/source"];
        let (key, enc) = self.line.clone();
        let mut ws = prove_roots(
            &self.host,
            &key,
            &enc,
            false,
            "fixture",
            WITH_PLUGINS,
            &roots,
        )
        .await?;
        let hello = read(&mut ws).await?;
        read(&mut ws).await?;
        let mut inventory = frame("runtime");
        inventory["frame"]["controller_epoch"] = hello["controller_epoch"].clone();
        let workers = alive.iter().map(|s| self.worker(s));
        inventory["frame"]["workers"] = json!(workers.collect::<Result<Vec<_>>>()?);
        ws.send(Message::Text(inventory.to_string().into())).await?;
        self.ws = ws;
        self.pump(1000).await
    }
    async fn wants(&mut self, session: &str, op: &str, source: Value) -> Result<Value> {
        let mut input = json!({"machine":"fixture","reason":"to \u{202e}read\nour tickets"});
        for (key, value) in source.as_object().context("source")? {
            input[key] = value.clone();
        }
        let args = json!({"name":"plugins.install","input":input});
        self.ask(session, op, "control.apply", args).await
    }
    async fn cards(&mut self) -> Result<Vec<Value>> {
        let person = browser("__Host-session=synthetic");
        let (status, body) = self.host.request(PATH, None, &person).await?;
        ensure!(status == 200, "{status} {body}");
        let body: Value = serde_json::from_str(&body)?;
        Ok(body["cards"].as_array().context("cards")?.clone())
    }
    /// What a person in this browser answers, while the Machine is at work.
    async fn decides(
        &mut self,
        card: &Value,
        install: bool,
        cookie: &str,
    ) -> Result<(u16, String)> {
        let body = json!({"session":card["session"],"operation":card["operation"],
            "binding":card["binding"],"install":install})
        .to_string();
        let (at, cookie) = (self.host.address(), browser(cookie));
        let asked = tasks::spawn(async move { post(at, &body, &cookie).await });
        while !asked.is_finished() {
            self.pump(50).await?;
        }
        asked.await?
    }
}

async fn post(at: stand::Address, body: &str, headers: &str) -> Result<(u16, String)> {
    let (head, body) = exchange(at, &format!("POST {PATH}"), headers, body).await?;
    Ok((head[9..12].parse()?, body))
}

/// The head and the body of an answer.
async fn exchange(
    at: stand::Address,
    what: &str,
    headers: &str,
    body: &str,
) -> Result<(String, String)> {
    let mut stream = at.connect().await?;
    let request = format!(
        "{what} HTTP/1.1\r\nHost: {NAME}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await?;
    let mut text = String::new();
    let _ = tokio::io::AsyncReadExt::read_to_string(&mut stream, &mut text).await;
    let (head, body) = text.split_once("\r\n\r\n").context("no answer")?;
    Ok((head.to_owned(), body.to_owned()))
}

/// Two sessions on a Machine that takes extensions, behind a local issuer.
async fn desk(root: &Path) -> Result<(Rig, Issuer)> {
    let cfg = config(root)?;
    let mut v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    fs::create_dir(root.join("known"))?;
    let pin = crate::extension_start::signed(
        &root.join("known"),
        false,
        false,
        ["known", "1.0.0", "ours"],
    )?;
    for (key, value) in [
        ("agent_calls", json!({"mode":"tasks"})),
        ("agent_messages", json!(true)),
        ("extension_catalog", json!([pin])),
        ("extension_requests", json!(["fixture"])),
        ("agent_reach", json!(["fixture"])),
        ("file_view", json!(["fixture"])),
        ("settings_upgrades", json!(true)),
    ] {
        v[key] = value;
    }
    v["account"]["policy"]["write_ms"] = json!(15_000);
    v["account"]["policy"]["lease_ms"] = json!(10_000);
    fs::write(&cfg, v.to_string())?;
    let issuer = Issuer::start(root, &cfg).await?;
    let v: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    let person = root
        .join("auth/persons")
        .join(format!("{:x}", Sha256::digest(b"synthetic")));
    let mut synthetic: Value = serde_json::from_slice(&fs::read(&person)?)?;
    synthetic["issuer"] = v["signin"]["v1_profile"]["issuer"].clone();
    fs::write(person, synthetic.to_string())?;
    let mut r = Rig::launch(root, cfg, Path::new(BIN)).await?;
    for id in ["one", "two", "three"] {
        let dir = root.join(id);
        fs::create_dir(&dir)?;
        crate::extension_start::signed(&dir, false, false, [id, "1.0.0", "someone"])?;
        let text = fs::read_to_string(dir.join("pin"))?;
        r.extensions.files.insert(format!("{id}.json"), text);
    }
    for session in ["n-a", TARGET] {
        r.person(create(session)).await?;
        r.until("a session did not start", |r| !r.texts(session).is_empty())
            .await?;
    }
    r.managed(&["n-a", TARGET]).await?;
    r.granted().await?;
    Ok((r, issuer))
}

#[tasks::test]
#[ignore = "staged service"]
async fn an_extension_is_installed_once_and_only_by_a_person_who_signed_in_just_now() -> Result<()>
{
    let root = tempfile::tempdir()?;
    let (mut r, issuer) = desk(root.path()).await?;
    let asked = r.wants("n-a", "one", json!({"file":"one.json"})).await?;
    assert_eq!(asked["value"]["phase"], "waiting_for_person", "{asked}");
    ensure!(asked["value"]["install"].is_null(), "{asked}");
    let second = r.wants("n-a", "more", json!({"file":"two.json"})).await?;
    assert_eq!(second["error"]["code"], "one_at_a_time", "{second}");
    let card = r.cards().await?[0].clone();
    assert_eq!(card["known"], false);
    assert_eq!(card["reason"], "to read our tickets", "{card}");

    // Nobody else, and not with an old sign-in. The card stays.
    ensure!(r.decides(&card, true, "none=1").await?.0 != 204);
    let (status, _) = r.decides(&card, true, "__Host-session=synthetic").await?;
    assert_eq!(status, 428);
    assert_eq!(r.cards().await?, std::slice::from_ref(&card));
    let person = issuer.sign_in(&r.host).await?;
    let mut other = card.clone();
    other["binding"] = json!(format!("sha256:{}", "0".repeat(64)));
    assert_eq!(r.decides(&other, true, &person).await?.0, 409);
    ensure!(r.extensions.installed.is_empty());

    // Two clicks are one command.
    let body = json!({"session":"n-a","operation":"one","binding":card["binding"],"install":true});
    let (at, text, headers) = (r.host.address(), body.to_string(), browser(&person));
    let twin = tasks::spawn(async move { post(at, &text, &headers).await });
    let first = r.decides(&card, true, &person).await?.0;
    let both = [first, twin.await??.0];
    ensure!(both == [204, 409] || both == [409, 204], "{both:?}");
    assert_eq!(r.extensions.installed, ["one"]);
    assert_eq!(r.control_receipt("one").await?["status"], "accepted");
    r.finish("n-a", "EndTurn").await?;
    r.until("the session was not told", |r| r.told().len() == 1)
        .await?;
    ensure!(r.told()[0].contains("was installed"), "{:?}", r.told());

    // The answer is lost with the service. It reads, and never sends again.
    r.extensions.silent = true;
    r.wants("n-a", "two", json!({"file":"two.json"})).await?;
    let card = r.cards().await?[0].clone();
    let body = json!({"session":"n-a","operation":"two","binding":card["binding"],"install":true});
    let (at, text, headers) = (r.host.address(), body.to_string(), browser(&person));
    let lost = tasks::spawn(async move { post(at, &text, &headers).await });
    r.until("no installation", |r| r.extensions.installed.len() == 2)
        .await?;
    r.host.child.kill().await?;
    ensure!(lost.await?.is_err());
    r.host = Process::start_with(&r.cfg, Path::new(BIN)).await?;
    r.managed(&["n-a", TARGET]).await?;
    r.granted().await?;
    r.until("the step was not read", |r| r.extensions.read > 0)
        .await?;
    r.pump(500).await?;
    assert_eq!(r.control_receipt("two").await?["status"], "accepted");
    assert_eq!(r.extensions.installed, ["one", "two"]);

    // What the Machine has is not what the person saw.
    r.wants("n-a", "three", json!({"file":"three.json"}))
        .await?;
    let card = r.cards().await?[0].clone();
    r.extensions.changed = true;
    let person = issuer.sign_in(&r.host).await?;
    assert_eq!(r.decides(&card, true, &person).await?.0, 409);
    let end = r.control_receipt("three").await?;
    assert_eq!(end["error"], "target_changed", "{end}");
    assert_eq!(r.extensions.installed.len(), 2);
    let many = r.wants("n-a", "four", json!({"file":"three.json"})).await?;
    assert_eq!(many["error"]["code"], "too_many", "{many}");

    ensure!(r.cards().await?.is_empty());
    r.host.stop().await
}

#[tasks::test]
#[ignore = "staged service"]
async fn a_requested_extension_cannot_pass_for_another_and_a_refusal_holds_for_every_session()
-> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut r, _issuer) = desk(root.path()).await?;
    for (file, parts) in [
        ("path", ["path", "1.0.0", "../../up"]),
        ("ours", ["new", "1.0.0", "O-urs"]),
        ("taken", ["known", "1.1.0", "someone"]),
    ] {
        let dir = root.path().join(file);
        fs::create_dir(&dir)?;
        crate::extension_start::signed(&dir, false, false, parts)?;
        let text = fs::read_to_string(dir.join("pin"))?;
        r.extensions.files.insert(format!("{file}.json"), text);
    }
    // Nobody knows the access mode of this session.
    let url = json!({"url":"https://files.invalid/tickets.json"});
    let url = r.wants("n-a", "url", url).await?;
    assert_eq!(url["error"]["code"], "needs_full_access", "{url}");

    let pin: Value = serde_json::from_slice(&fs::read(root.path().join("known/pin"))?)?;
    // The catalog says everything that the order has to name.
    let input =
        json!({"name":"plugins.catalog","selection":{"limit":200,"chars":4000,"describe":false}});
    let said = r.ask("n-a", "", "control.read", input).await?;
    let listed = &said["value"]["page"]["data"];
    let offer = &listed["on_offer"][0];
    let artifact = offer["artifact_digest"].clone();
    assert_eq!(artifact, pin["release"]["artifact_digest"], "{said}");
    assert_eq!(listed["authentications"][0]["provider_id"], "codex");
    let catalog =
        json!({"plugin":offer["plugin_id"],"version":offer["plugin_version"],"digest":artifact});
    r.wants("n-a", "known", catalog.clone()).await?;
    let card = r.cards().await?[0].clone();
    assert_eq!(card["known"], true);
    let (status, _) = r.decides(&card, false, "__Host-session=synthetic").await?;
    assert_eq!(status, 204);
    let again = r.wants(TARGET, "again", catalog).await?;
    assert_eq!(again["value"]["error"], "refused_before", "{again}");

    for (session, file, why) in [
        ("n-a", "path", "invalid_extension"),
        ("n-a", "ours", "publisher_mismatch"),
        (TARGET, "taken", "publisher_mismatch"),
    ] {
        let source = json!({"file":format!("{file}.json")});
        let end = r.wants(session, file, source).await?;
        assert_eq!(end["value"]["error"], why, "{file} {end}");
    }

    // The card says whose extension it replaces.
    let text = artifact.as_str().context("digest")?.to_owned();
    r.extensions.has = Some(("one".into(), text));
    let event = json!({"type":"event","event":{"event":"plugin_inventory","observed_at_ms":1,"plugins":[{
        "plugin_id":"one","plugin_version":"0.1.0","plugin_kind":"workspace_extension","generation_digest":artifact,
        "installation_revision":format!("installation-{}", "a".repeat(64)),"contract_fingerprint":artifact,
        "state":"active","active_session_leases":0,"replica_state":"absent","materialization_state":"not_installed"}]}});
    r.ws.send(Message::Text(event.to_string().into())).await?;
    r.pump(300).await?;
    r.wants(TARGET, "one", json!({"file":"one.json"})).await?;
    let card = r.cards().await?[0].clone();
    assert_eq!(card["replaces"], "0.1.0", "{card}");
    assert_eq!(card["replaces_publisher"], "ours", "{card}");

    // One more session is not one more set of questions for the person.
    r.person(create("n-third")).await?;
    r.until("no session", |r| r.launched().len() == 3).await?;
    r.managed(&["n-a", TARGET, "n-third"]).await?;
    r.granted().await?;
    let many = r
        .wants("n-third", "more", json!({"file":"two.json"}))
        .await?;
    assert_eq!(many["error"]["code"], "too_many", "{many}");
    r.host.stop().await
}

/// Nobody learns the end of an install. The next one waits until the Machine can
/// no longer start the lost one. Then a press installs what its card shows, once.
#[tasks::test]
#[ignore = "staged service"]
async fn a_person_goes_on_after_a_lost_end_and_never_installs_twice() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (mut r, issuer) = desk(root.path()).await?;
    let person = issuer.sign_in(&r.host).await?;
    r.extensions.deaf = Some(String::new());
    r.wants("n-a", "lost", json!({"file":"two.json"})).await?;
    let card = r.cards().await?[0].clone();
    assert_eq!(r.decides(&card, true, &person).await?.0, 504);
    assert_eq!(r.extensions.installed, ["two"]);
    assert_eq!(r.decides(&card, true, &person).await?.0, 409);

    r.wants(TARGET, "next", json!({"file":"two.json"})).await?;
    let card = r.cards().await?[0].clone();
    let (status, why) = r.decides(&card, true, &person).await?;
    ensure!(
        status == 409 && why.contains("no known end"),
        "{status} {why}"
    );
    assert_eq!(r.cards().await?, std::slice::from_ref(&card));
    assert_eq!(r.extensions.installed.len(), 1);

    r.pump(125_000).await?;
    let person = issuer.sign_in(&r.host).await?;
    assert_eq!(r.decides(&card, true, &person).await?.0, 204);
    assert_eq!(r.extensions.installed, ["two", "two"]);
    assert_eq!(r.decides(&card, true, &person).await?.0, 409);

    // The Machine speaks of the lost one again. That changes only its receipt.
    r.extensions.deaf = None;
    r.pump(12_000).await?;
    assert_eq!(r.control_receipt("lost").await?["status"], "accepted");
    assert_eq!(r.extensions.installed.len(), 2);

    // The lost one was applied after all. The card shows an empty place.
    r.extensions.deaf = Some(String::new());
    r.wants("n-a", "late", json!({"file":"three.json"})).await?;
    let card = r.cards().await?[0].clone();
    assert_eq!(r.decides(&card, true, &person).await?.0, 504);
    r.wants(TARGET, "again", json!({"file":"three.json"}))
        .await?;
    let card = r.cards().await?[0].clone();
    r.pump(125_000).await?;
    r.extensions.changed = true;
    let person = issuer.sign_in(&r.host).await?;
    assert_eq!(r.decides(&card, true, &person).await?.0, 409);
    assert_eq!(r.extensions.installed.len(), 3);
    let (_, left) = r.host.request(PATH, None, &browser(&person)).await?;
    assert_eq!(left, r#"{"cards":[]}"#);
    r.host.stop().await
}

/// The release before knows neither the question nor the setting. It changes
/// nothing, and the way forward finds the open card again and only reads the
/// install that a person confirmed.
#[tasks::test]
#[ignore = "staged service"]
async fn an_open_and_a_confirmed_extension_survive_the_release_before() -> Result<()> {
    let before = std::env::var_os("RETURN_SERVICE").map(PathBuf::from);
    let before = before.as_deref().unwrap_or(Path::new(BIN));
    let root = tempfile::tempdir()?;
    let (mut r, issuer) = desk(root.path()).await?;
    let person = issuer.sign_in(&r.host).await?;
    r.extensions.silent = true;
    r.wants("n-a", "sent", json!({"file":"two.json"})).await?;
    let card = r.cards().await?[0].clone();
    let body = json!({"session":"n-a","operation":"sent","binding":card["binding"],"install":true});
    let (at, text, headers) = (r.host.address(), body.to_string(), browser(&person));
    let lost = tasks::spawn(async move { post(at, &text, &headers).await });
    r.until("no installation", |r| r.extensions.installed.len() == 1)
        .await?;
    r.wants(TARGET, "open", json!({"file":"one.json"})).await?;
    let open = r.cards().await?;
    ensure!(
        open.len() == 1 && open[0]["operation"] == "open",
        "{open:?}"
    );

    r.host.child.kill().await?;
    ensure!(lost.await?.is_err());
    let settings = fs::read(&r.cfg)?;
    r.check_return(before)?;
    let read = r.extensions.read;
    r.host = Process::start_with(&r.cfg, before).await?;
    r.managed(&["n-a", TARGET]).await?;
    r.pump(1500).await?;
    assert_eq!(r.extensions.installed, ["two"]);
    assert_eq!(r.extensions.read, read);

    r.host.child.kill().await?;
    fs::write(&r.cfg, settings)?;
    r.host = Process::start_with(&r.cfg, Path::new(BIN)).await?;
    r.managed(&["n-a", TARGET]).await?;
    r.granted().await?;
    assert_eq!(r.cards().await?, open);
    r.until("the step was not read", |r| r.extensions.read > read)
        .await?;
    r.pump(500).await?;
    assert_eq!(r.control_receipt("sent").await?["status"], "accepted");
    assert_eq!(r.extensions.installed, ["two"]);
    r.host.stop().await
}
