// Only for the isolated GUI guest. The service and the Pack are unmodified.
use super::*;

#[tokio::test]
#[ignore = "persistent synthetic GUI guest only"]
async fn gui_guest() -> Result<()> {
    if std::env::var_os("GUEST_READY").is_none() {
        return Ok(());
    }
    let root = tempfile::tempdir()?;
    let root = root.path();
    let binary = PathBuf::from(std::env::var("GUEST_SERVICE")?);
    let pack = PathBuf::from(std::env::var("SESSION_FIXTURE")?);
    let cfg = initialize_account(root, "codex", true, &binary, &pack)?;
    let mut config: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    config["additional_origins"] = json!([std::env::var("GUEST_ORIGIN")?]);
    config["signin"]["session_seconds"] = json!(43200);
    config["page"] = json!(std::env::var("GUEST_PAGE")?);
    fs::write(&cfg, config.to_string())?;
    let host = Process::start_with(&cfg, &binary).await?;
    let (key, enc) = enroll(&host, root).await?;
    let mut socket = online(&host, &key, &enc).await?;
    let session = "n-recorded";
    api(
        &host,
        &json!({"tag":"create","session":session,"operation":"create","provider":"codex"}),
    )
    .await?;
    fs::write(
        std::env::var("GUEST_READY")?,
        json!({"address":host.addr,"root":root}).to_string(),
    )?;
    let mut seq = 0;
    let mut pending: Option<Pending> = None;
    let mut beat = tokio::time::interval(Duration::from_secs(8));
    loop {
        let line = tokio::select! {
            _ = beat.tick() => {
                let msg = json!({"type":"heartbeat","sent_at_ms":Time.now().day_ms});
                socket.send(Message::Text(msg.to_string().into())).await?;
                continue;
            }
            line = socket.next() => line.context("Machine line closed")??,
        };
        let msg: Value = serde_json::from_str(line.to_text()?)?;
        if msg["frame"]["type"] != "core_command" {
            continue;
        }
        let cmd = &msg["frame"]["command"];
        println!("MACHINE {cmd}");
        let events = match cmd["command"].as_str() {
            Some("ensure_session") => {
                send(
                    &mut socket,
                    json!({"type":"snapshot","worker":snapshot(cmd)}),
                )
                .await?;
                vec![json!({"event":"status","state":"running"})]
            }
            Some("prompt") => {
                ensure!(pending.is_none(), "overlapping prompt");
                let question = Pending::open(cmd, seq)?;
                let events = question.events();
                pending = Some(question);
                events
            }
            Some("permission") => pending
                .take()
                .context("no open question")?
                .finish(Some(cmd))?,
            Some("cancel_turn") => {
                let question = pending.take().context("no open turn")?;
                ensure!(cmd["cmid"] == question.turn, "wrong turn");
                question.finish(None)?
            }
            _ => anyhow::bail!("unexpected command {cmd}"),
        };
        for event in events {
            seq += 1;
            send(&mut socket,json!({"type":"worker_event","session_id":session,"worker_epoch":"w","runtime_seq":seq,"event":event})).await?;
        }
    }
}

// These are prompt selectors for the offline guest only. Exercise opaque IDs
// and misleading prefixes as well as the ordinary provider-shaped offers.
fn options(prompt: &str) -> Value {
    let (yes, no, always) = match prompt {
        "DU3 yes-no" => ("yes", "no", false),
        "DU3 once" => ("allow_once", "reject_once", false),
        "DU3 always" => ("allow_always", "reject_always", true),
        "DU3 reversed" => ("reject-now", "allow-now", false),
        "DU3 reversed always" => ("deny", "allow", true),
        "DU3 unknown" => {
            return json!([
                {"optionId":"allow","name":"Refer to operator","kind":"other"}
            ]);
        }
        _ => ("allow", "deny", false),
    };
    let (allow_name, reject_name, allow_kind, reject_kind) = if always {
        (
            "Always allow",
            "Always reject",
            "allow_always",
            "reject_always",
        )
    } else {
        ("Allow once", "Reject", "allow_once", "reject_once")
    };
    json!([
        {"optionId":yes,"name":allow_name,"kind":allow_kind},
        {"optionId":no,"name":reject_name,"kind":reject_kind}
    ])
}

struct Pending {
    request: String,
    prompt: String,
    turn: Value,
    options: Value,
}

impl Pending {
    fn open(cmd: &Value, seq: u64) -> Result<Self> {
        let prompt = cmd["content"][0]["text"]
            .as_str()
            .context("missing prompt")?;
        Ok(Self {
            request: format!("ask-{seq}"),
            prompt: prompt.to_owned(),
            turn: cmd["command_id"].clone(),
            options: options(prompt),
        })
    }

    fn events(&self) -> Vec<Value> {
        vec![
            json!({"event":"turn_started","turn_id":self.turn,"command_id":self.turn}),
            json!({"event":"update","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":self.prompt}}}),
            json!({"event":"permission_request","request_id":self.request,"tool_call":{"toolCallId":self.turn,"title":"Continue?","kind":"execute"},"options":self.options}),
        ]
    }

    fn finish(self, choice: Option<&Value>) -> Result<Vec<Value>> {
        let mut events = Vec::new();
        // The wire puts kind on the request. Resolution references exactly
        // that request and option, even if the option ID looks like a verdict.
        let selected = if let Some(cmd) = choice {
            ensure!(
                cmd["request_id"] == self.request,
                "wrong permission request"
            );
            let id = cmd["option_id"].as_str().context("missing option")?;
            Some(
                self.options
                    .as_array()
                    .context("missing offer")?
                    .iter()
                    .find(|o| o["optionId"] == id)
                    .context("unoffered option")?,
            )
        } else {
            None
        };
        events.push(json!({"event":"permission_resolved","request_id":self.request,"option_id":selected.map(|o|&o["optionId"])}));
        if let Some(option) = selected {
            println!("DECISION {} {option}", self.request);
            if matches!(option["kind"].as_str(), Some("allow_once" | "allow_always")) {
                events.push(json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("New receipt {}",self.prompt)}}}));
            }
        }
        let reason = if choice.is_some() {
            "end_turn"
        } else {
            "cancelled"
        };
        events.push(json!({"event":"turn_ended","turn_id":self.turn,"stop_reason":reason}));
        Ok(events)
    }
}

#[test]
fn denied_never_emits_a_success_receipt() -> Result<()> {
    for (text, id, kind) in [
        ("test", "deny", "reject_once"),
        ("DU3 yes-no", "no", "reject_once"),
        ("DU3 once", "reject_once", "reject_once"),
        ("DU3 always", "reject_always", "reject_always"),
        ("DU3 reversed", "allow-now", "reject_once"),
        ("DU3 reversed always", "allow", "reject_always"),
        ("DU3 unknown", "allow", "other"),
        ("test", "allow", "allow_once"),
        ("DU3 yes-no", "yes", "allow_once"),
        ("DU3 once", "allow_once", "allow_once"),
        ("DU3 always", "allow_always", "allow_always"),
        ("DU3 reversed", "reject-now", "allow_once"),
        ("DU3 reversed always", "deny", "allow_always"),
    ] {
        let pending = question(text)?;
        let offer = pending.events();
        assert!(
            offer[2]["options"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["optionId"] == id && o["kind"] == kind)
        );
        let events = pending.finish(Some(&json!({"request_id":"ask-1","option_id":id})))?;
        for event in offer.iter().chain(&events) {
            serde_json::from_value::<machine_wire::RuntimeEvent>(event.clone())?;
        }
        assert_eq!(
            events[0],
            json!({"event":"permission_resolved","request_id":"ask-1","option_id":id})
        );
        assert_eq!(events.last().unwrap()["event"], "turn_ended");
        if kind.starts_with("allow_") {
            assert_eq!(
                events[1]["update"]["content"]["text"],
                format!("New receipt {text}")
            );
        } else {
            assert_eq!(events.len(), 2);
        }
    }
    Ok(())
}

fn question(text: &str) -> Result<Pending> {
    Pending::open(&json!({"content":[{"text":text}],"command_id":"turn"}), 1)
}

#[test]
fn refuses_foreign_decisions_and_closes_the_question_on_stop() -> Result<()> {
    for cmd in [
        json!({"request_id":"other","option_id":"allow"}),
        json!({"request_id":"ask-1","option_id":"missing"}),
    ] {
        assert!(question("test")?.finish(Some(&cmd)).is_err());
    }
    let events = question("test")?.finish(None)?;
    assert_eq!(
        events,
        vec![
            json!({"event":"permission_resolved","request_id":"ask-1","option_id":null}),
            json!({"event":"turn_ended","turn_id":"turn","stop_reason":"cancelled"})
        ]
    );
    Ok(())
}
