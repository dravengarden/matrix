//! Exercise the worker's real prompt loop against a fake ACP endpoint.
use super::*;

#[tokio::test]
async fn empty_stream_is_visible_and_never_resubmitted() {
    for provider in ["claude-code", "claude-deepseek", "matrix-pi-anthropic"] {
        empty_stream(provider).await;
    }
}

async fn empty_stream(provider: &'static str) {
    let (state, sink) = activity_fixture(provider);
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let notifications = state.clone();
    let main_state = state.clone();
    let client = Client
        .v1()
        .on_receive_notification(
            async move |notification: SessionNotification,
                        _: ConnectionTo<Agent>|
                        -> Result<(), Error> {
                handle_session_notification(&notifications, &notification);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_with(
            ByteStreams::new(client_write.compat_write(), client_read.compat()),
            async move |cx: ConnectionTo<Agent>| {
                run_session(
                    &main_state,
                    cx,
                    None.into(),
                    PathBuf::from(CWD),
                    &mut command_rx,
                    provider,
                    &startup,
                )
                .await
            },
        );
    let peer = async {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        for (method, result) in [
            (
                "initialize",
                json!({"protocolVersion": 1, "agentCapabilities": {}}),
            ),
            ("session/new", json!({"sessionId": NATIVE})),
        ] {
            let request: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(request["method"], method);
            send_json(
                &mut writer,
                json!({"jsonrpc":"2.0", "id":request["id"], "result":result}),
            )
            .await;
        }
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        let (complete, mut completed) = oneshot::channel();
        command_tx
            .send(AgentCommand::Prompt(
                vec![ContentBlock::Text(
                    agent_client_protocol::v1::schema::TextContent::new("only once"),
                )],
                Some("once".into()),
                Some(complete),
            ))
            .unwrap();
        let message = "API Error: Stream ended without receiving any events";
        let mut writes = 0;
        // Wait for settlement, including any backoff. Do not close the
        // endpoint after its first reply or race the retry with a sleep.
        let failure = loop {
            tokio::select! {
                result = &mut completed => break result.unwrap().unwrap_err(),
                line = lines.next_line() => {
                    let request: Value = serde_json::from_str(&line.unwrap().unwrap()).unwrap();
                    assert_eq!(request["method"], "session/prompt");
                    assert_eq!(request["params"]["sessionId"], NATIVE);
                    assert_eq!(request["params"]["prompt"][0]["text"], "only once");
                    writes += 1;
                    send_json(&mut writer, json!({"jsonrpc":"2.0","id":request["id"],
                        "error":{"code":-32603,"message":message}})).await;
                }
            }
        };
        assert_eq!(writes, 1, "{provider} session/prompt count");
        assert!(failure.contains(message), "{provider} {failure}");
        drop(command_tx);
        phase.wait_for(|_| false).await.unwrap_err();
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(client, peer);
        assert!(result.is_ok(), "{provider} {result:?}");
    })
    .await
    .expect("bounded empty stream fixture");
    let events = sink.hub.snapshot(SESSION).unwrap().0;
    assert!(events.iter().any(|event| matches!(&event.event,
        Event::TurnEnd { stop_reason, .. } if stop_reason.starts_with("error:") && stop_reason.contains("Stream ended without receiving any events")
    )), "{provider} must show the failure in the transcript");
    let behavior = crate::provider::behavior(provider);
    assert!(!behavior.error_rules.is_empty(), "missing {provider} rules");
    assert!(
        behavior
            .error_rules
            .iter()
            .all(|rule| !rule.retry_once_without_visible_update)
    );
}
