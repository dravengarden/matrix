use super::*;

/// Maximum time to wait for a single Controller handshake frame (`Challenge` or
/// `Welcome`) once the WebSocket upgrade succeeds. Failing fast at 15 s lets
/// the rapid-retry window recover from a half-open or stalled carrier well
/// inside the Controller's 60 s Machine reconnect grace period, instead of
/// idling until the 45 s server handshake timeout.
pub(super) const MACHINE_HANDSHAKE_FRAME_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) struct PreDialHelloSnapshot {
    pub(super) components: Vec<ComponentInventory>,
    pub(super) plugins: Vec<crate::machine_protocol::PluginInventory>,
    pub(super) browser: Option<crate::machine_protocol::machine_browser::Capability>,
}

/// Collect slow local inventories before opening the WebSocket so subprocess
/// `--version` probes and plugin/browser scans never eat into the Controller's
/// Challenge -> Hello deadline.
pub(super) async fn collect_hello_snapshot(
    config: &ControllerConfig,
) -> anyhow::Result<PreDialHelloSnapshot> {
    let (components, plugins, browser) = tokio::join!(
        collect_inventory(&config.components, config.zed_adapter_socket.as_deref()),
        config.providers.inventory_for_hello(),
        config.browsers.hello_capability_async(),
    );
    Ok(PreDialHelloSnapshot {
        components,
        plugins: plugins?,
        browser,
    })
}

pub(super) async fn send_resident_hello<S>(
    socket: &mut S,
    config: &ControllerConfig,
    hello: MachineHello,
) -> anyhow::Result<()>
where
    S: futures::Sink<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    let report = crate::config::device_report::signed(
        &config.identity,
        &hello.machine_id,
        hello.challenge_id.as_deref().unwrap_or_default(),
        &config.device_config.current(),
    );
    let mut frame = serde_json::to_value(MachineFrame::Hello { hello })?;
    match report {
        Ok(report) => frame["device_report"] = report,
        Err(error) => tracing::warn!(%error, "omitting unsigned Device observation"),
    }
    send_text_with_timeout(
        socket,
        frame.to_string(),
        MACHINE_FRAME_SEND_TIMEOUT,
        "Machine hello send timed out",
    )
    .await
    .context(reconnect::Unreachable)
}

async fn send_text_with_timeout<S>(
    socket: &mut S,
    text: String,
    timeout: Duration,
    timeout_msg: &'static str,
) -> anyhow::Result<()>
where
    S: futures::Sink<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    tokio::time::timeout(timeout, socket.send(Message::Text(text.into())))
        .await
        .context(timeout_msg)??;
    Ok(())
}

pub(super) async fn send_frame<S>(socket: &mut S, frame: &MachineFrame) -> anyhow::Result<()>
where
    S: futures::Sink<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    send_frame_with_timeout(socket, frame, MACHINE_FRAME_SEND_TIMEOUT).await
}

pub(super) async fn send_frame_with_timeout<S>(
    socket: &mut S,
    frame: &MachineFrame,
    timeout: Duration,
) -> anyhow::Result<()>
where
    S: futures::Sink<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
{
    let text = serde_json::to_string(frame).context("serializing Machine frame")?;
    send_text_with_timeout(socket, text, timeout, "Machine frame send timed out").await
}

pub(super) async fn receive_handshake_frame<S>(
    socket: &mut S,
    phase: &'static str,
) -> anyhow::Result<MachineFrame>
where
    S: futures::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    receive_handshake_frame_with_timeout(socket, phase, MACHINE_HANDSHAKE_FRAME_TIMEOUT).await
}

async fn receive_handshake_frame_with_timeout<S>(
    socket: &mut S,
    phase: &'static str,
    timeout: Duration,
) -> anyhow::Result<MachineFrame>
where
    S: futures::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    match tokio::time::timeout(timeout, receive_frame(socket)).await {
        Ok(Ok(frame)) => Ok(frame),
        Ok(Err(error)) => Err(error.context(reconnect::Unreachable)),
        Err(elapsed) => Err(anyhow::Error::new(elapsed)
            .context(format!("Machine handshake {phase} timed out"))
            .context(reconnect::Unreachable)),
    }
}

pub(super) async fn receive_frame<S>(socket: &mut S) -> anyhow::Result<MachineFrame>
where
    S: futures::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        match socket.next().await {
            Some(Ok(Message::Text(text))) => {
                return serde_json::from_str(&text).context("parsing Machine frame");
            }
            Some(Ok(Message::Close(_))) | None => bail!("Machine WebSocket closed"),
            Some(Err(error)) => return Err(error).context("reading Machine WebSocket"),
            Some(Ok(_)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::stream;

    #[tokio::test]
    async fn handshake_receive_timeout_marks_error_unreachable_for_rapid_retry() {
        let mut stalled =
            stream::pending::<Result<Message, tokio_tungstenite::tungstenite::Error>>();
        let error = receive_handshake_frame_with_timeout(
            &mut stalled,
            "challenge",
            Duration::from_millis(15),
        )
        .await
        .expect_err("stalled handshake must time out");
        assert!(error.downcast_ref::<reconnect::Unreachable>().is_some());
        assert_eq!(crate::logs::failure_reason(&error), "timeout");
    }

    #[tokio::test]
    async fn handshake_close_marks_error_unreachable_while_explicit_reject_parses_cleanly() {
        let mut closed = stream::iter([Ok(Message::Close(None))]);
        let error =
            receive_handshake_frame_with_timeout(&mut closed, "welcome", Duration::from_secs(1))
                .await
                .expect_err("closed socket must error");
        assert!(error.downcast_ref::<reconnect::Unreachable>().is_some());

        let reject_text = serde_json::to_string(&MachineFrame::Reject {
            reason: "bad signature".into(),
        })
        .unwrap();
        let mut rejected = stream::iter([Ok(Message::Text(reject_text.into()))]);
        let frame =
            receive_handshake_frame_with_timeout(&mut rejected, "welcome", Duration::from_secs(1))
                .await
                .expect("explicit Reject frame parses so caller can back off");
        assert!(matches!(frame, MachineFrame::Reject { .. }));
    }
}
