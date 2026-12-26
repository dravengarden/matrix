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

type Lookup = Result<Vec<u8>, &'static str>;

async fn lookup(
    claim: Result<Claim>,
    read: impl AsyncFnOnce(&Claim) -> Result<Option<Record>, &'static str>,
) -> Lookup {
    let Ok(claim) = claim else {
        return Err("claim_unavailable");
    };
    let record = read(&claim).await?.ok_or("missing_record")?;
    let Ok(evidence) = claim.evidence(&record) else {
        return Err("verdict_refused");
    };
    Ok(evidence.to_string().into_bytes())
}

async fn reply(
    mut peer: UnixStream,
    reader: Option<u32>,
    find: impl AsyncFnOnce(String) -> Lookup,
) {
    let uid = peer.peer_cred().ok().map(|cred| cred.uid());
    let mut commit = None;
    let operation = async {
        let mut buf = Vec::new();
        if (&mut peer).take(41).read_to_end(&mut buf).await.is_err() {
            return Err("query_read_failed");
        }
        commit = String::from_utf8(buf).ok().filter(|s| oid(s));
        if uid.is_none() {
            return Err("peer_unknown");
        }
        if reader.is_none() {
            return Err("policy_unavailable");
        }
        if uid != reader {
            return Err("wrong_peer");
        }
        let bytes = find(commit.clone().ok_or("invalid_query")?).await?;
        if peer.write_all(&bytes).await.is_err() {
            return Err("reply_failed");
        }
        Ok(())
    };
    let reason = match tokio::time::timeout(Duration::from_secs(3), operation).await {
        Ok(Ok(())) => return,
        Ok(Err(reason)) => reason,
        Err(_) => "timeout",
    };
    log(json!({"reason":reason,"peer_uid":uid,"commit":commit}));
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
            reply(peer, policy().ok().map(|p| p.reader_uid), async |commit| {
                let journal = recovery::current(&state).await.map_err(|cause| {
                    tracing::warn!(%commit, %cause, "release journal reconciliation failed");
                    "journal_unavailable"
                })?;
                let review = journal.review(&commit).map_err(|cause| {
                    tracing::warn!(%commit, %cause, "release journal refused review");
                    "verdict_refused"
                })?;
                drop(journal);
                lookup(Claim::load(&commit, &review.votes[0].call), async |claim| {
                    let store = state.store.as_ref().ok_or("store_unavailable")?;
                    match store.managed_call(&claim.parent, &claim.call).await {
                        Ok(found) => Ok(found),
                        Err(_) => Err("record_read_failed"),
                    }
                })
                .await
            })
            .await;
        }
    });
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn review_record_reader_audits_each_refusal() -> Result<()> {
    let id = "a".repeat(40);
    for reason in [
        "wrong_peer",
        "invalid_query",
        "claim_unavailable",
        "missing_record",
        "verdict_refused",
        "timeout",
        "store_unavailable",
        "record_read_failed",
        "policy_unavailable",
    ] {
        let (mut client, server) = UnixStream::pair()?;
        let uid = server.peer_cred()?.uid();
        let invalid = reason == "invalid_query";
        client
            .write_all(if invalid {
                b"raw secret query"
            } else {
                id.as_bytes()
            })
            .await?;
        client.shutdown().await?;
        let reader = match reason {
            "wrong_peer" => Some(uid ^ 1),
            "policy_unavailable" => None,
            _ => Some(uid),
        };
        reply(server, reader, async |commit| {
            assert_eq!(commit, id);
            assert!(!matches!(
                reason,
                "wrong_peer" | "invalid_query" | "policy_unavailable"
            ));
            let claim = if reason == "claim_unavailable" {
                Err(anyhow::anyhow!("missing"))
            } else {
                Ok(super::tests::fixture())
            };
            lookup(claim, async |c| match reason {
                "timeout" => std::future::pending().await,
                "missing_record" => Ok(None),
                "verdict_refused" => Ok(Some(super::tests::record(c).unwrap())),
                "store_unavailable" | "record_read_failed" => Err(reason),
                _ => panic!("lookup should have failed before accessing the store"),
            })
            .await
        })
        .await;
        let event = EVENTS.with(|e| e.borrow_mut().pop().unwrap());
        assert_eq!(
            event,
            json!({"peer_uid":uid,"reason":reason,"commit":(!invalid).then_some(&id)})
        );
    }
    Ok(())
}
