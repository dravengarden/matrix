//! The session's connection to Matrix from inside a view.
//!
//! The Machine replaces its gateway, socket and capability whenever it
//! restarts, and keeps every session's beside each other. A view therefore
//! gets one stable socket of its own. The keeper forwards each request to the
//! gateway that is current for this session, and only this one.

use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::managed_calls::protocol::MAX_FRAME_BYTES;

/// Names beside each other in the view's shared directory.
pub(super) const CONTEXT: &str = "calls.json";
const SOCKET: &str = "calls";
const MAX_CLIENTS: usize = 32;

pub(super) struct Relay(tokio::task::AbortHandle);

impl Drop for Relay {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Deserialize)]
struct Context {
    schema: u16,
    socket: PathBuf,
    capability: String,
}

impl Relay {
    /// Serve `directory`, forwarding to whatever gateway `current` names.
    pub(super) fn serve(directory: &Path, current: &Path) -> Result<Self> {
        let mut entropy = [0_u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut entropy);
        let capability: String = entropy.iter().map(|byte| format!("{byte:02x}")).collect();
        // A socket path is bounded; the directory's descriptor is a short name.
        let handle = std::fs::File::open(directory)?;
        let short = format!(
            "/proc/self/fd/{}/{SOCKET}",
            std::os::fd::AsRawFd::as_raw_fd(&handle)
        );
        let listener = UnixListener::bind(short).context("binding the session's call socket")?;
        let context = json!({
            "schema": 1,
            "socket": format!("{}/{SOCKET}", super::view::SHARED),
            "capability": capability,
        });
        // Clients refuse a context that anybody else could read. Replace one that
        // an earlier keeper left.
        let path = directory.join(CONTEXT);
        let _ = std::fs::remove_file(&path);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?
            .write_all(context.to_string().as_bytes())?;
        let shared = Arc::new((capability, current.to_owned()));
        let task = tokio::spawn(async move {
            let mut clients = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    biased;
                    _ = clients.join_next(), if !clients.is_empty() => {}
                    accepted = listener.accept() => {
                        let Ok((client, _)) = accepted else { return };
                        if clients.len() < MAX_CLIENTS {
                            let shared = Arc::clone(&shared);
                            clients.spawn(async move {
                                let _ = forward(client, &shared.0, &shared.1).await;
                            });
                        }
                    }
                }
            }
        });
        Ok(Self(task.abort_handle()))
    }
}

async fn refuse(mut client: UnixStream, code: &str) -> Result<()> {
    let refusal = json!({
        "schema": 1,
        "state": "error",
        "error": {"code": code, "admission": "not_submitted"},
    });
    client.write_all(format!("{refusal}\n").as_bytes()).await?;
    Ok(())
}

async fn gateway(current: &Path, request: &mut Value) -> Result<UnixStream> {
    let context: Context = serde_json::from_slice(&tokio::fs::read(current).await?)?;
    anyhow::ensure!(context.schema == 1, "unsupported call context");
    request["capability"] = json!(context.capability);
    Ok(UnixStream::connect(&context.socket).await?)
}

async fn forward(mut client: UnixStream, capability: &str, current: &Path) -> Result<()> {
    let mut line = Vec::new();
    let mut reader = BufReader::new(&mut client).take(MAX_FRAME_BYTES as u64 + 1);
    let read = reader.read_until(b'\n', &mut line);
    tokio::time::timeout(Duration::from_secs(5), read).await??;
    let request = serde_json::from_slice::<Value>(&line).ok();
    let Some(mut request) = request.filter(Value::is_object) else {
        return refuse(client, "invalid_contract").await;
    };
    if request["capability"] != capability {
        return refuse(client, "permission_denied").await;
    }
    // Nothing was submitted yet: while the Machine restarts, say so.
    let Ok(mut gateway) = gateway(current, &mut request).await else {
        return refuse(client, "gateway_unavailable").await;
    };
    let mut frame = serde_json::to_vec(&request)?;
    frame.push(b'\n');
    gateway.write_all(&frame).await?;
    // The answer ends the exchange. A client that leaves is passed on to the
    // gateway, which then decides.
    let (mut from_client, mut to_client) = client.split();
    let (mut from_gateway, mut to_gateway) = gateway.split();
    let client_side = async {
        let _ = tokio::io::copy(&mut from_client, &mut to_gateway).await;
        let _ = to_gateway.shutdown().await;
        std::future::pending::<()>().await;
    };
    tokio::select! {
        answered = tokio::io::copy(&mut from_gateway, &mut to_client) => drop(answered?),
        () = client_side => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn ask(directory: &Path, capability: &str) -> Value {
        let mut stream = UnixStream::connect(directory.join(SOCKET)).await.unwrap();
        let request = json!({"schema": 1, "capability": capability, "action": "x"});
        stream
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer).await.unwrap();
        serde_json::from_str(&answer).unwrap()
    }

    /// A gateway that answers with the capability it was given.
    fn gateway(directory: &Path, name: &str, context: &Path) -> tokio::task::JoinHandle<()> {
        let socket = directory.join(name);
        let listener = UnixListener::bind(&socket).unwrap();
        std::fs::write(
            context,
            json!({"schema": 1, "socket": socket, "capability": name}).to_string(),
        )
        .unwrap();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let answer = json!({"as": request["capability"]});
                let _ = reader
                    .get_mut()
                    .write_all(format!("{answer}\n").as_bytes())
                    .await;
            }
        })
    }

    #[tokio::test]
    async fn one_socket_follows_the_gateway_across_a_machine_restart() {
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        let current = root.path().join("session.json");
        std::fs::write(shared.join(CONTEXT), "left by an earlier keeper").unwrap();
        let _relay = Relay::serve(&shared, &current).unwrap();
        let context: Value =
            serde_json::from_slice(&std::fs::read(shared.join(CONTEXT)).unwrap()).unwrap();
        assert_eq!(context["socket"], "/tmp/.matrix/calls");
        // The session's own client takes it.
        assert!(crate::managed_calls::cli::read_wiring(&shared.join(CONTEXT)).is_ok());
        let capability = context["capability"].as_str().unwrap();

        let absent = ask(&shared, capability).await;
        assert_eq!(absent["error"]["code"], "gateway_unavailable");
        assert_eq!(absent["error"]["admission"], "not_submitted");
        let first = gateway(root.path(), "first", &current);
        assert_eq!(ask(&shared, capability).await["as"], "first");
        first.abort();
        std::fs::remove_file(&current).unwrap();
        let _second = gateway(root.path(), "second", &current);
        assert_eq!(ask(&shared, capability).await["as"], "second");
        // The gateway's own capability is worth nothing here.
        let refused = ask(&shared, "second").await;
        assert_eq!(refused["error"]["code"], "permission_denied");
        // Nothing in the view names the real gateway.
        for entry in std::fs::read_dir(&shared).unwrap().flatten() {
            if entry.file_type().unwrap().is_file() {
                let text = std::fs::read_to_string(entry.path()).unwrap();
                assert!(!text.contains("second"));
            }
        }
    }
}
