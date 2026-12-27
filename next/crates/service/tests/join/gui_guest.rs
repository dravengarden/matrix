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
    let mut turn = Value::Null;
    let mut prompt = Value::Null;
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
                turn = cmd["command_id"].clone();
                prompt = cmd["content"][0]["text"].clone();
                vec![
                    json!({"event":"turn_started","turn_id":turn,"command_id":turn}),
                    json!({"event":"update","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":prompt}}}),
                    json!({"event":"permission_request","request_id":format!("ask-{seq}"),"tool_call":{"toolCallId":turn,"title":"Continue?","kind":"execute"},"options":[{"optionId":"allow","name":"Allow once","kind":"allow_once"},{"optionId":"deny","name":"Reject","kind":"reject_once"}]}),
                ]
            }
            Some("permission") => vec![
                json!({"event":"permission_resolved","request_id":cmd["request_id"],"option_id":cmd["option_id"]}),
                json!({"event":"update","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":format!("New receipt {}",prompt.as_str().unwrap())}}}),
                json!({"event":"turn_ended","turn_id":turn,"stop_reason":"end_turn"}),
            ],
            Some("cancel_turn") => {
                vec![json!({"event":"turn_ended","turn_id":turn,"stop_reason":"cancelled"})]
            }
            _ => anyhow::bail!("unexpected command {cmd}"),
        };
        for event in events {
            seq += 1;
            send(&mut socket,json!({"type":"worker_event","session_id":session,"worker_epoch":"w","runtime_seq":seq,"event":event})).await?;
        }
    }
}
