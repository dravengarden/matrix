//! Pictures from the first ask to the edited one, with a synthetic Machine
//! and account. No provider draws anything here.
use super::*;

const FIRST: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
const SECOND: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

struct Lab {
    _root: tempfile::TempDir,
    host: Process,
    ws: Socket,
    grant: Value,
    /// Commands that came while another one was awaited.
    early: Vec<Value>,
    floor: Option<Floor>,
}
/// The network rule of the synthetic Machine. Each connection asks for it
/// again, and a Google worker starts only after a signed answer.
struct Floor {
    key: PathBuf,
    digest: String,
    connection: String,
}
impl Floor {
    const ADDRESS: &str = "192.0.2.10";
    /// The service reads the rule from the Nix store only.
    fn policy(root: &Path, public: &str) -> Result<(String, String)> {
        let body = public.split(' ').nth(1).context("key")?;
        let pin = format!("{:x}", Sha256::digest(STANDARD.decode(body)?));
        let text = format!(
            "version = 1\nenrollment_key_sha256 = \"{pin}\"\ndeny_vendors = [\"anthropic\"]\n[vendor.google]\nipv4_egress = \"{}\"\nrequire_network = \"ipv4_only_v1\"\n",
            Self::ADDRESS
        );
        let file = root.join("image-test-floor.toml");
        fs::write(&file, &text)?;
        let added = Command::new("nix-store").arg("--add").arg(&file).output()?;
        ensure!(
            added.status.success(),
            "{}",
            String::from_utf8_lossy(&added.stderr)
        );
        Ok((
            String::from_utf8(added.stdout)?.trim().into(),
            format!("{:x}", Sha256::digest(&text)),
        ))
    }
    fn answer(&self, ping: &[u8]) -> Result<Option<String>> {
        let prefix = machine_link::FLOOR_PREFIX;
        let Some(nonce) = std::str::from_utf8(ping)?.strip_prefix(prefix) else {
            return Ok(None);
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis();
        // The signature covers the fields in this order.
        let facts = format!(
            r#"{{"authorized":{{"anthropic":false,"google":true}},"ipv4_egress":"{}","global_ipv6_route":false,"floor_file_digest":"{}","confinement_capable":true,"boot_id":"e2c77538-2aa4-46df-9642-540c4782d297","observed_at_ms":{now}}}"#,
            Self::ADDRESS,
            self.digest
        );
        let proof = format!(r#"["{prefix}","{}","{nonce}",{facts}]"#, self.connection);
        let signature = json!(sign(&self.key, proof.as_bytes())?);
        Ok(Some(format!(
            r#"{prefix}{{"challenge":"{nonce}","facts":{facts},"signature":{signature}}}"#
        )))
    }
}
/// The next frame, with the floor answered on the way.
async fn frame_of(ws: &mut Socket, floor: Option<&Floor>) -> Result<Value> {
    loop {
        let message = timeout(Duration::from_secs(4), ws.next())
            .await?
            .context("closed")??;
        match message {
            Message::Ping(bytes) => {
                if let Some(text) = floor.map(|f| f.answer(&bytes)).transpose()?.flatten() {
                    ws.send(Message::Text(text.into())).await?;
                }
            }
            Message::Pong(_) => {}
            message => return Ok(serde_json::from_str(message.to_text()?)?),
        }
    }
}
impl Lab {
    async fn open(own_account: bool) -> Result<Self> {
        let root = tempfile::tempdir()?;
        let path = config(root.path())?;
        let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
        cfg["agent_calls"] = json!({"mode":"tasks"});
        cfg["agent_widgets"] = json!(true);
        cfg["image_generations"] = json!([cfg["account"]["provider_generation_digest"]]);
        if own_account {
            cfg["image_own_account"] = json!(true);
        }
        let plugin = json!({"plugin_id":"codex","plugin_version":cfg["account"]["provider_version"],
            "plugin_kind":"agent_provider","generation_digest":cfg["account"]["provider_generation_digest"],
            "contract_fingerprint":"contract","state":"active","active_session_leases":0,
            "replica_state":"absent","materialization_state":"not_installed"});
        fs::write(&path, cfg.to_string())?;
        let host = Process::start(&path).await?;
        let (key, enc) = enroll(&host, root.path()).await?;
        let mut ws = online(&host, &key, &enc).await?;
        let inventory = json!({"type":"event","event":{"event":"plugin_inventory","observed_at_ms":1,"plugins":[plugin]}});
        ws.send(Message::Text(inventory.to_string().into())).await?;
        api(&host, &create("n-a")).await?;
        let id = request(&mut ws, "n-a").await?;
        reply(&mut ws, id, "/worktrees/n-a", true).await?;
        let grant = grant(&mut ws).await?;
        let start = workers::next(&mut ws, "ensure_session").await?;
        let prompt = workers::ready(&mut ws, &start, "w").await?;
        let id = &prompt["command_id"];
        event(
            &mut ws,
            2,
            json!({"event":"turn_started","turn_id":id,"command_id":id}),
        )
        .await?;
        Ok(Self {
            _root: root,
            host,
            ws,
            grant,
            early: vec![],
            floor: None,
        })
    }
    /// An Antigravity session beside the one signed-in Codex account of its
    /// Machine. `spare` adds a second Codex account that never signed in.
    async fn google(spare: bool) -> Result<Self> {
        let root = tempfile::tempdir()?;
        let path = config(root.path())?;
        let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
        accounts::add_placement(root.path(), &mut cfg, false, "antigravity")?;
        let google = cfg["accounts"]["other"].clone();
        if spare {
            let mut idle = cfg["account"].clone();
            idle["provider_account_id"] = json!("33333333-3333-4444-5555-666666666666");
            cfg["accounts"]["spare"] = idle;
        }
        let key = root.path().join("key");
        let public = keypair(&key)?;
        let (rule, digest) = Floor::policy(root.path(), &public)?;
        cfg["floors"] = json!({"fixture":{"path":rule,"digest":digest}});
        cfg["agent_calls"] = json!({"mode":"tasks"});
        cfg["image_generations"] = json!([cfg["account"]["provider_generation_digest"]]);
        fs::write(&path, cfg.to_string())?;
        sign_in(
            root.path(),
            "other",
            "antigravity",
            accounts::SECOND,
            &google,
        )?;

        let host = Process::start(&path).await?;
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
        let asked = challenge(&host).await?;
        let floor = Floor {
            key: key.clone(),
            digest,
            connection: asked.1["challenge_id"].as_str().context("id")?.into(),
        };
        let roots = ["/", "/source"];
        let mut ws = prove_to(
            &host,
            asked,
            &key,
            &encryption,
            false,
            "fixture",
            "test",
            &roots,
        )
        .await?;
        let welcome = frame_of(&mut ws, Some(&floor)).await?;
        assert_eq!(welcome["type"], "welcome");
        frame_of(&mut ws, Some(&floor)).await?;
        let mut workers = frame("runtime");
        workers["frame"]["controller_epoch"] = welcome["controller_epoch"].clone();
        ws.send(Message::Text(workers.to_string().into())).await?;
        let mut lab = Self {
            _root: root,
            host,
            ws,
            grant: Value::Null,
            early: vec![],
            floor: Some(floor),
        };
        lab.installed(&cfg, true).await?;

        api(&lab.host, &json!({"tag":"create","session":"n-a","provider":"antigravity","operation":"one","project":"demo","first":"keep"})).await?;
        let ask = lab.next(|c| c["command"] == "adapter_request").await?;
        reply(
            &mut lab.ws,
            ask["request_id"].clone(),
            "/worktrees/n-a",
            true,
        )
        .await?;
        let ask = lab.worker("attest_existing_colocated").await?;
        let pending = &ask["pending"];
        let proof = json!({"schema":1,"phase":"colocated_v1","pending":pending,"worktree_incarnation":"tree-1",
            "workspace":{"id":pending["workspace_id"],"worktree_id":"n-a","source_path":"/source","cwd":ask["expected_cwd"]}});
        let attested = json!({"type":"event","event":{"event":"adapter_response","request_id":ask["request_id"],"accepted":true,"payload":proof}});
        lab.ws
            .send(Message::Text(attested.to_string().into()))
            .await?;
        let (id, action) = lab.round("install_call_gateway").await?;
        lab.grant = action["grant"].clone();
        lab.tell(&id, json!({"kind":"call_gateway"})).await?;
        let start = lab.worker("ensure_session").await?;
        assert_eq!(start["session"]["provider"], "antigravity");
        let mut w = snapshot(&start);
        w["generation"] = start["session"]["generation"].clone();
        send(&mut lab.ws, json!({"type":"snapshot","worker":w})).await?;
        event(&mut lab.ws, 1, json!({"event":"status","state":"running"})).await?;
        let prompt = lab.worker("prompt").await?;
        let id = &prompt["command_id"];
        event(
            &mut lab.ws,
            2,
            json!({"event":"turn_started","turn_id":id,"command_id":id}),
        )
        .await?;
        Ok(lab)
    }
    /// What the Machine has installed, with or without Codex.
    async fn installed(&mut self, cfg: &Value, codex: bool) -> Result<()> {
        let row = |a: &Value| {
            json!({"plugin_id":a["provider"],"plugin_version":a["provider_version"],
            "plugin_kind":"agent_provider","generation_digest":a["provider_generation_digest"],
            "contract_fingerprint":"contract","state":"active","active_session_leases":0,
            "replica_state":"absent","materialization_state":"not_installed"})
        };
        let mut plugins = vec![row(&cfg["accounts"]["other"])];
        if codex {
            plugins.push(row(&cfg["account"]));
        }
        let text = json!({"type":"event","event":{"event":"plugin_inventory","observed_at_ms":1,"plugins":plugins}});
        Ok(self.ws.send(Message::Text(text.to_string().into())).await?)
    }
    /// One picture from the ask to the end of its turn. The call and its child.
    async fn paint(&mut self, op: &str, ask: &Value) -> Result<(String, String)> {
        self.send(op, "calls.start", ask.clone()).await?;
        let (id, action) = self.round("prepare_managed_round").await?;
        let child = action["round"]["child_session_id"]
            .as_str()
            .context("child")?
            .to_owned();
        assert_eq!(action["round"]["source_cwd"], "/worktrees/n-a");
        self.prepared(&id, &child).await?;
        let started = self.answer(op).await?;
        assert_eq!(started["state"], "ok", "{started}");
        let call = started["value"]["call_id"].as_str().context("call")?;
        Ok((call.to_owned(), child))
    }
    async fn next(&mut self, wanted: impl Fn(&Value) -> bool) -> Result<Value> {
        if let Some(at) = self.early.iter().position(&wanted) {
            return Ok(self.early.remove(at));
        }
        loop {
            let v = frame_of(&mut self.ws, self.floor.as_ref()).await?;
            let command = if v["frame"]["type"] == "core_command" {
                &v["frame"]["command"]
            } else {
                &v["command"]
            };
            if command.is_null() {
                continue;
            }
            if wanted(command) {
                return Ok(command.clone());
            }
            self.early.push(command.clone());
        }
    }
    async fn worker(&mut self, kind: &str) -> Result<Value> {
        self.next(|c| c["command"] == kind).await
    }
    async fn send(&mut self, op: &str, action: &str, arguments: Value) -> Result<()> {
        let ask =
            json!({"kind":"agent_invoke","action":action,"arguments":arguments,"operation":op});
        let frame = json!({"type":"event","event":{"event":"managed_call","request_id":op,"grant":self.grant,"action":ask}});
        Ok(self
            .ws
            .send(Message::Text(frame.to_string().into()))
            .await?)
    }
    async fn answer(&mut self, op: &str) -> Result<Value> {
        let reply = self
            .next(|c| c["command"] == "managed_call_reply" && c["request_id"] == op)
            .await?;
        Ok(reply["response"].clone())
    }
    async fn ask(&mut self, op: &str, action: &str, arguments: Value) -> Result<Value> {
        self.send(op, action, arguments).await?;
        self.answer(op).await
    }
    /// What the service wants of the image part of the Machine.
    async fn round(&mut self, kind: &str) -> Result<(Value, Value)> {
        let command = self
            .next(|c| c["request"]["action"]["kind"] == kind)
            .await?;
        Ok((
            command["request_id"].clone(),
            command["request"]["action"].clone(),
        ))
    }
    async fn tell(&mut self, id: &Value, response: Value) -> Result<()> {
        let frame = json!({"type":"event","event":{"event":"execution_response","request_id":id,"response":response}});
        Ok(self
            .ws
            .send(Message::Text(frame.to_string().into()))
            .await?)
    }
    async fn prepared(&mut self, id: &Value, child: &str) -> Result<()> {
        self.tell(id, json!({"kind":"managed_round","prepared":{"cwd":format!("/state/managed/{child}/workspace"),
            "input_revision":"r","head":"","index_tree":"","worktree_tree":"","files":[]}})).await
    }
    /// One turn of the child, from its worker start to its picture.
    async fn draw(&mut self, child: &str, epoch: &str, data: &str) -> Result<(Value, Value)> {
        let start = self.worker("ensure_session").await?;
        assert_eq!(start["session"]["session_id"], child);
        let binding = &start["session"]["execution_binding"];
        assert_eq!(binding["profile"], "image_v1");
        assert_eq!(binding["parent_session_id"], "n-a");
        let mut w = snapshot(&start);
        w["worker_epoch"] = json!(epoch);
        w["generation"] = start["session"]["generation"].clone();
        send(&mut self.ws, json!({"type":"snapshot","worker":w})).await?;
        let says = |seq: u64, body: Value| json!({"type":"worker_event","session_id":child,"worker_epoch":epoch,"runtime_seq":seq,"event":body});
        send(&mut self.ws, says(1, json!({"event":"ready"}))).await?;
        send(
            &mut self.ws,
            says(
                2,
                json!({"event":"agent_session_id","agent_session_id":"thread","materialized":true}),
            ),
        )
        .await?;
        let prompt = self.worker("prompt").await?;
        assert_eq!(prompt["session_id"], child);
        let id = &prompt["command_id"];
        for (seq, body) in [
            json!({"event":"turn_started","turn_id":id,"command_id":id}),
            json!({"event":"update","update":{"sessionUpdate":"tool_call_update","toolCallId":"draw","status":"completed",
                "cowboyGeneratedImage":true,"content":[{"type":"content","content":{"type":"image","mimeType":"image/png","data":data}}]}}),
            json!({"event":"turn_ended","turn_id":id,"stop_reason":"EndTurn"}),
        ]
        .into_iter()
        .enumerate()
        {
            send(&mut self.ws, says(seq as u64 + 3, body)).await?;
        }
        Ok((start, prompt))
    }
    async fn finished(&mut self, call: &str) -> Result<()> {
        for n in 0..50 {
            let view = self
                .ask(
                    &format!("look-{call}-{n}"),
                    "calls.inspect",
                    json!({"call_id":call}),
                )
                .await?;
            if view["value"]["state"] == "delivery_pending" {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        anyhow::bail!("the picture was not finished")
    }
    /// The files of a finished round, as calls.result delivers them.
    async fn deliver(&mut self, call: &str, child: &str) -> Result<Value> {
        let op = format!("result-{call}");
        self.send(&op, "calls.result", json!({"call_id":call}))
            .await?;
        let (id, action) = self.round("deliver_managed_artifact").await?;
        let delivery = &action["delivery"];
        assert_eq!(delivery["call_id"], call);
        assert_eq!(delivery["child_session_id"], child);
        let name = delivery["artifact"]["id"].as_str().context("artifact")?;
        let path = format!("/state/managed/{child}/artifacts/{name}");
        self.tell(&id, json!({"kind":"managed_artifact","path":path}))
            .await?;
        let result = self.answer(&op).await?;
        assert_eq!(result["value"]["state"], "completed", "{result}");
        let artifact = result["value"]["result"]["artifacts"][0].clone();
        assert_eq!(artifact["path"], path);
        assert_eq!(artifact["machine_id"], "fixture");
        Ok(artifact)
    }
    /// What the page gets for the picture, and that nobody else gets it.
    async fn shown(&self, artifact: &Value, data: &str) -> Result<()> {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let url = artifact["url"]
            .as_str()
            .context("url")?
            .replace("/api/artifacts/", "/v1/images/");
        assert_ne!(self.host.request(&url, None, "").await?.0, 200);
        let mut stream = tokio::net::TcpStream::connect(self.host.addr).await?;
        let ask = format!(
            "GET {url} HTTP/1.1\r\nHost: {NAME}\r\nCookie: __Host-session=synthetic\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(ask.as_bytes()).await?;
        let mut answer = vec![];
        timeout(Duration::from_secs(5), stream.read_to_end(&mut answer)).await??;
        let head = String::from_utf8_lossy(&answer[..answer.len().min(1024)]).into_owned();
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(
            head.contains("image/png") && head.contains("nosniff"),
            "{head}"
        );
        assert!(answer.ends_with(&STANDARD.decode(data)?));
        Ok(())
    }
}

/// A completed sign-in of one more account, as the service would record it.
fn sign_in(root: &Path, scope: &str, provider: &str, id: &str, account: &Value) -> Result<()> {
    let db = Journal::open(&root.join("ledger"), &root.join("witness"))?;
    db.write_with(|tx| {
        let binding = json!({"machine":"fixture","provider":provider,"account_id":id,"method":"google-subscription",
            "provider_version":account["provider_version"],"generation_digest":account["provider_generation_digest"],"fingerprint":"native"});
        tx.execute(
            "INSERT INTO native_logins VALUES(?,'login-two',1,?,'person:person',0,'completed',?)",
            (scope, binding.to_string(), format!("{:x}", Sha256::digest(b"subject"))),
        )?;
        Ok(())
    })?;
    let auth = Authority::new(db, Time);
    let policy = serde_json::from_value(account["policy"].clone())?;
    auth.open(scope, policy, &[], None).unwrap();
    let approval = "test".into();
    auth.handover(scope, 1, Step::OwnLogin { approval })
        .unwrap();
    let login = Login {
        machine: "fixture".into(),
        generation: 1,
    };
    auth.logged_in(scope, login).unwrap();
    auth.close().unwrap();
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn an_antigravity_session_draws_once_with_the_codex_account() -> Result<()> {
    let mut lab = Lab::google(false).await?;
    let paint = json!({"capability":"image.generate","instruction":"a red dot"});
    let (call, child) = lab.paint("paint", &paint).await?;

    // The answer was lost and Codex has gone meanwhile.
    let cfg: Value = serde_json::from_slice(&fs::read(lab._root.path().join("settings.json"))?)?;
    lab.installed(&cfg, false).await?;
    let mut other = Value::Null;
    for n in 0..50 {
        let offer = json!({"capability":"image.generate"});
        other = lab
            .ask(&format!("offer-{n}"), "calls.capabilities", offer)
            .await?;
        if other["state"] == "error" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(other["error"]["admission"], "not_submitted", "{other}");
    let again = lab.ask("paint", "calls.start", paint.clone()).await?;
    assert_eq!(again["value"]["call_id"], call, "{again}");
    lab.installed(&cfg, true).await?;

    let (start, _) = lab.draw(&child, "one", FIRST).await?;
    assert_eq!(start["session"]["provider"], "codex");
    assert_eq!(start["session"]["provider_account_id"], UUID);
    lab.finished(&call).await?;
    let drawn = lab.deliver(&call, &child).await?;
    lab.shown(&drawn, FIRST).await?;
    assert!(
        !lab.early
            .iter()
            .any(|c| c["request"]["action"]["kind"] == "prepare_managed_round")
    );
    lab.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_signed_out_codex_account_is_never_replaced_by_another() -> Result<()> {
    let mut lab = Lab::google(true).await?;
    let paint = json!({"capability":"image.generate","instruction":"a red dot"});
    let answer = lab.ask("paint", "calls.start", paint).await?;
    assert_eq!(
        answer["error"]["code"], "image_account_ambiguous",
        "{answer}"
    );
    assert_eq!(answer["error"]["admission"], "not_submitted");
    lab.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_picture_is_drawn_shown_and_edited_in_the_same_conversation() -> Result<()> {
    let mut lab = Lab::open(true).await?;
    for capability in ["image.generate", "image.edit"] {
        let offer = lab
            .ask(
                capability,
                "calls.capabilities",
                json!({"capability":capability}),
            )
            .await?;
        assert_eq!(offer["value"]["available"], true, "{offer}");
        assert_eq!(offer["value"]["capability"], capability);
        assert_eq!(offer["value"]["limits"]["input_files"], 4);
    }

    let paint = json!({"capability":"image.generate","instruction":"a red dot","title":"Dot"});
    lab.send("paint", "calls.start", paint.clone()).await?;
    let (id, action) = lab.round("prepare_managed_round").await?;
    let round = &action["round"];
    let child = round["child_session_id"]
        .as_str()
        .context("child")?
        .to_owned();
    assert_eq!(round["files"], json!([]));
    assert_eq!(round["workspace_id"], "project-1");
    assert_eq!(round["source_cwd"], "/worktrees/n-a");
    lab.prepared(&id, &child).await?;
    let started = lab.answer("paint").await?;
    assert_eq!(started["state"], "ok", "{started}");
    assert_eq!(started["value"]["purpose"], "image_generate");
    let first = started["value"]["call_id"]
        .as_str()
        .context("call")?
        .to_owned();
    let (start, prompt) = lab.draw(&child, "one", FIRST).await?;
    let text = prompt["content"][0]["text"].as_str().context("prompt")?;
    assert!(text.ends_with("a red dot"), "{text}");
    lab.finished(&first).await?;
    // The same operation tells of the same round and prepares nothing.
    assert_eq!(
        lab.ask("paint", "calls.start", paint).await?["value"]["call_id"],
        first
    );
    let drawn = lab.deliver(&first, &child).await?;
    lab.shown(&drawn, FIRST).await?;

    // The caller shows it in its own conversation.
    let document = json!({"schema":"cowboy.widget/1","title":"Dot","root":{"type":"stack","children":[
        {"type":"image","alt":"dot","src":{"kind":"artifact","url":drawn["url"]}}]}});
    let widget = lab
        .ask(
            "show",
            "widgets.publish",
            json!({"widget_id":"dot","document":document}),
        )
        .await?;
    assert_eq!(widget["state"], "ok", "{widget}");

    let edit = json!({"capability":"image.edit","instruction":"make it blue","files":["art/a.png"],"child_session_id":child});
    lab.send("edit", "calls.start", edit.clone()).await?;
    // Its worker ends before the Machine replaces the folder below it.
    let sleep = lab.worker("hibernate_session").await?;
    assert_eq!(sleep["session_id"], child);
    assert!(
        !lab.early
            .iter()
            .any(|c| c["request"]["action"]["kind"] == "prepare_managed_round")
    );
    let mut w = snapshot(&start);
    w["worker_epoch"] = json!("one");
    w["generation"] = start["session"]["generation"].clone();
    w["last_runtime_seq"] = json!(5);
    w["agent_session_id"] = json!("thread");
    w["state"] = json!("exited");
    w["exit_detail"] = json!("hibernated");
    send(&mut lab.ws, json!({"type":"snapshot","worker":w})).await?;
    let (id, action) = lab.round("prepare_managed_round").await?;
    assert_eq!(action["round"]["child_session_id"], child);
    assert_eq!(action["round"]["files"], json!(["art/a.png"]));
    lab.tell(
        &id,
        json!({"kind":"managed_round_refused","code":"context_unreadable"}),
    )
    .await?;
    let refused = lab.answer("edit").await?;
    assert_eq!(refused["error"]["code"], "context_unreadable", "{refused}");
    assert_eq!(refused["error"]["admission"], "not_submitted");

    lab.send("edit", "calls.start", edit).await?;
    let (id, _) = lab.round("prepare_managed_round").await?;
    lab.prepared(&id, &child).await?;
    let started = lab.answer("edit").await?;
    assert_eq!(started["value"]["purpose"], "image_edit", "{started}");
    assert_eq!(started["value"]["child_session_id"], child);
    let second = started["value"]["call_id"]
        .as_str()
        .context("call")?
        .to_owned();
    assert_ne!(first, second);
    let (start, prompt) = lab.draw(&child, "two", SECOND).await?;
    assert_eq!(start["session"]["agent_session_id"], "thread");
    let text = prompt["content"][0]["text"].as_str().context("prompt")?;
    assert!(
        text.contains(r#"["art/a.png"]"#) && text.ends_with("make it blue"),
        "{text}"
    );
    lab.finished(&second).await?;
    let edited = lab.deliver(&second, &child).await?;
    assert_ne!(edited["id"], drawn["id"]);
    // The earlier picture stays what it was.
    for (call, artifact, data) in [(&first, &drawn, FIRST), (&second, &edited, SECOND)] {
        let again = lab
            .ask(
                &format!("again-{call}"),
                "calls.result",
                json!({"call_id":call}),
            )
            .await?;
        assert_eq!(again["value"]["result"]["artifacts"], json!([artifact]));
        lab.shown(artifact, data).await?;
    }
    let analysis = json!({"purpose":"analysis","instruction":"read","child_session_id":child});
    let other = lab.ask("other", "calls.start", analysis).await?;
    assert_eq!(other["state"], "error", "{other}");
    lab.host.stop().await
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn a_codex_session_draws_on_its_own_account_only_when_allowed() -> Result<()> {
    let mut lab = Lab::open(false).await?;
    for (op, action, args) in [
        (
            "offer",
            "calls.capabilities",
            json!({"capability":"image.edit"}),
        ),
        (
            "paint",
            "calls.start",
            json!({"capability":"image.generate","instruction":"a dot"}),
        ),
    ] {
        let answer = lab.ask(op, action, args).await?;
        assert_eq!(answer["error"]["code"], "same_agent", "{answer}");
    }
    lab.host.stop().await
}
