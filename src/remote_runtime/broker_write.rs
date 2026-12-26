//! How frames reach the broker. A command to a worker is only written with what
//! the last look at its account admitted.
use std::time::Duration;

use anyhow::{Context as _, Result};

use super::{Frame, account_gate, write_frame};

const BROKER_FRAME_SEND_TIMEOUT: Duration = Duration::from_secs(15);

/// Every frame but a command that uses an account or stops something. That one needs
/// its last look ([`write_command`]).
pub(super) async fn write_broker_frame<W: tokio::io::AsyncWrite + Unpin + Send>(
    writer: &mut W,
    frame: &Frame,
) -> Result<()> {
    let uses_account = |command| account_gate::account_use(command) != account_gate::Use::Neither;
    anyhow::ensure!(
        !matches!(frame, Frame::CoreCommand { command } if uses_account(command)),
        "a command was written without its last look"
    );
    write_in_time(writer, frame).await
}

/// Takes what [`account_gate::look`] admitted, before anything waits.
pub(super) fn write_command<W: tokio::io::AsyncWrite + Unpin + Send>(
    writer: &mut W,
    admitted: account_gate::Admitted,
) -> impl Future<Output = Result<()>> + Send {
    let command = admitted.into_command();
    async move { write_in_time(writer, &Frame::CoreCommand { command }).await }
}

async fn write_in_time<W: tokio::io::AsyncWrite + Unpin + Send>(
    writer: &mut W,
    frame: &Frame,
) -> Result<()> {
    tokio::time::timeout(BROKER_FRAME_SEND_TIMEOUT, write_frame(writer, frame))
        .await
        .context("Machine broker frame write timed out")??;
    Ok(())
}
