use super::*;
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
    tokio::time::timeout(
        MACHINE_FRAME_SEND_TIMEOUT,
        socket.send(Message::Text(frame.to_string().into())),
    )
    .await
    .context("Machine hello send timed out")??;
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
    tokio::time::timeout(timeout, socket.send(Message::Text(text.into())))
        .await
        .context("Machine frame send timed out")??;
    Ok(())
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
