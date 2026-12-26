//! The local signer receives both bound verdicts. Issuance binds the number and the exact signed payload.
use super::*;
use crate::{server::AppState, view_review::Review};
use std::{
    os::unix::fs::{FileTypeExt, PermissionsExt},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    net::{UnixListener, UnixStream},
};

type Lookup = Result<Review, &'static str>;

async fn lookup(
    claim: Result<Claim>,
    read: impl AsyncFnOnce(&Claim) -> Result<Option<Record>, &'static str>,
) -> Result<Record, &'static str> {
    let Ok(claim) = claim else {
        return Err("claim_unavailable");
    };
    let record = read(&claim).await?.ok_or("missing_record")?;
    if claim.evidence(&record).is_err() {
        return Err("verdict_refused");
    };
    Ok(record)
}

async fn reply(
    mut peer: UnixStream,
    reader: Option<u32>,
    dir: &Path,
    find: impl AsyncFnOnce(String) -> Lookup,
) {
    let uid = peer.peer_cred().ok().map(|cred| cred.uid());
    let mut commit = None;
    let operation = async {
        let mut buf = Vec::new();
        if (&mut peer).take(41).read_to_end(&mut buf).await.is_err() {
            return Err("query_read_failed");
        }
        if buf.len() != 41 || buf.pop() != Some(b'!') {
            return Err("invalid_query");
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
        find(commit.clone().ok_or("invalid_query")?).await
    };
    let reason = match tokio::time::timeout(Duration::from_secs(3), operation).await {
        Ok(Ok(review)) => {
            let path = dir.to_owned();
            if tokio::task::spawn_blocking(move || exchange(&path, peer, &review))
                .await
                .is_ok_and(|r| r.is_ok())
            {
                return;
            }
            "reply_failed"
        }
        Ok(Err(reason)) => reason,
        Err(_) => "timeout",
    };
    log(json!({"reason":reason,"peer_uid":uid,"commit":commit}));
}

// Run the short final handover on a blocking thread. The signer disconnects
// before building, then requests the same proof again for issuance.
fn exchange(dir: &Path, peer: UnixStream, review: &Review) -> Result<()> {
    use std::io::{Read, Write};
    let mut stream = peer.into_std()?;
    stream.set_nonblocking(false)?;
    let timeout = Some(Duration::from_secs(5));
    stream.set_write_timeout(timeout)?;
    stream.set_read_timeout(timeout)?;
    let mut journal = Journal::open(dir)?;
    ensure!(
        journal.for_signing(&review.commit)? == *review,
        "changed review"
    );
    let data = serde_json::to_vec(review)?;
    let started = std::time::Instant::now();
    stream.write_all(&u32::try_from(data.len())?.to_be_bytes())?;
    stream.write_all(&data)?;
    let mut bytes = [0; 8];
    stream.read_exact(&mut bytes)?;
    let number = u64::from_be_bytes(bytes);
    if number > 0 {
        let mut digest = [0; 32];
        stream.read_exact(&mut digest)?;
        ensure!(
            started.elapsed() < Duration::from_secs(5),
            "expired review handover"
        );
        journal.signed(review, number, digest)?;
        stream.write_all(&digest)?;
        return Ok(());
    }
    stream.write_all(b"ok")?;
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
            reply(
                peer,
                policy().ok().map(|p| p.reader_uid),
                Path::new(ROOT),
                async |commit| {
                    let journal = recovery::current(&state).await.map_err(|cause| {
                        tracing::warn!(%commit, %cause, "release journal reconciliation failed");
                        "journal_unavailable"
                    })?;
                    let review = journal.for_signing(&commit).map_err(|cause| {
                        tracing::warn!(%commit, %cause, "release journal refused review");
                        "verdict_refused"
                    })?;
                    drop(journal);
                    for vote in &review.votes {
                        let record = lookup(Claim::load(&commit, &vote.call), async |claim| {
                            let store = state.store.as_ref().ok_or("store_unavailable")?;
                            match store.managed_call(&claim.parent, &claim.call).await {
                                Ok(found) => Ok(found),
                                Err(_) => Err("record_read_failed"),
                            }
                        })
                        .await?;
                        if record.input_revision.as_ref() != Some(&vote.revision)
                            || record.configuration.as_ref().and_then(|c| c.get("model"))
                                != Some(&vote.model)
                            || record.provider != vote.provider
                            || record.preset.as_ref() != Some(&vote.preset)
                            || record.provider_account_id.as_ref().map(|a| a.as_str())
                                != Some(vote.account.as_str())
                            || record.result.as_ref().and_then(|r| r["text"].as_str())
                                != Some(vote.text.as_str())
                        {
                            return Err("verdict_refused");
                        }
                    }
                    Ok(review)
                },
            )
            .await;
        }
    });
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn review_record_reader_audits_each_refusal() -> Result<()> {
    use tokio::io::AsyncWriteExt;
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
        let frame = format!("{id}!");
        client
            .write_all(if invalid {
                b"raw secret query"
            } else {
                frame.as_bytes()
            })
            .await?;
        client.shutdown().await?;
        let reader = match reason {
            "wrong_peer" => Some(uid ^ 1),
            "policy_unavailable" => None,
            _ => Some(uid),
        };
        reply(server, reader, Path::new("."), async |commit| {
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
            .await?;
            unreachable!()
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

#[cfg(test)]
pub(crate) fn test_peer(path: &Path) -> Result<std::os::unix::net::UnixStream> {
    let (client, server) = std::os::unix::net::UnixStream::pair()?;
    server.set_nonblocking(true)?;
    let dir = path.to_owned();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let stream = UnixStream::from_std(server).unwrap();
                let uid = stream.peer_cred().unwrap().uid();
                reply(stream, Some(uid), &dir, async |commit| {
                    let Ok(j) = Journal::open(&dir) else {
                        return Err("journal_unavailable");
                    };
                    let Ok(review) = j.for_signing(&commit) else {
                        return Err("verdict_refused");
                    };
                    Ok(review)
                })
                .await;
            });
    });
    Ok(client)
}
