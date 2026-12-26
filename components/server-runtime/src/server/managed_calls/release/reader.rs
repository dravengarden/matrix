//! The dedicated relay can query a full commit, never submit a decision.
use super::*;
use crate::server::AppState;
use std::{
    os::unix::fs::{FileTypeExt, PermissionsExt},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
};

async fn query(peer: &mut UnixStream, reader: u32) -> Result<String> {
    let uid = peer.peer_cred()?.uid();
    ensure!(uid == reader, "wrong peer");
    let mut buf = Vec::new();
    peer.take(41).read_to_end(&mut buf).await?;
    let commit = String::from_utf8(buf)?;
    ensure!(oid(&commit), "invalid query");
    Ok(commit)
}

async fn reply(mut peer: UnixStream, state: &AppState) -> Result<()> {
    let commit = query(&mut peer, policy()?.reader_uid).await?;
    let claim = Claim::load(&commit)?;
    let record = state
        .store
        .as_ref()
        .context("no store")?
        .managed_call(&claim.parent, &claim.call)
        .await?
        .context("no record")?;
    let evidence = claim.evidence(&record)?;
    peer.write_all(&serde_json::to_vec(&evidence)?).await?;
    Ok(())
}

fn listen() -> Result<UnixListener> {
    policy()?;
    let socket = Path::new(RUN).join("record.sock");
    if let Ok(m) = fs::symlink_metadata(&socket) {
        ensure!(
            m.file_type().is_socket()
                && std::os::unix::net::UnixStream::connect(&socket)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused),
            "socket busy"
        );
        fs::remove_file(&socket)?;
    }
    let server = UnixListener::bind(&socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o666))?;
    Ok(server)
}

pub fn start(state: &Arc<AppState>) {
    if !Path::new(HOST).exists() {
        return;
    }
    let Ok(server) = listen() else {
        tracing::error!("release review reader unavailable");
        return;
    };
    let mut shutdown = state.shutdown.clone();
    let state = Arc::downgrade(state);
    tokio::spawn(async move {
        loop {
            let connection = tokio::select! {
                _=shutdown.changed()=>break,
                c=server.accept()=>c,
            };
            let (Ok((peer, _)), Some(state)) = (connection, state.upgrade()) else {
                break;
            };
            let _ = tokio::time::timeout(Duration::from_secs(3), reply(peer, &state)).await;
        }
    });
}

#[cfg(test)]
#[tokio::test]
async fn review_record_reader_checks_kernel_identity_and_frame() -> Result<()> {
    for (allow, length) in [(false, 40), (true, 40), (true, 41)] {
        let (mut client, mut server) = UnixStream::pair()?;
        let uid = server.peer_cred()?.uid();
        client.write_all(&vec![b'a'; length]).await?;
        client.shutdown().await?;
        assert_eq!(
            query(&mut server, if allow { uid } else { uid ^ 1 })
                .await
                .is_ok(),
            allow && length == 40
        );
    }
    Ok(())
}
