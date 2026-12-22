use super::{ActorPackExecutor, ActorSnapshot, PoolInstance};
use anyhow::{Result, ensure};
use axum::http::{HeaderName, HeaderValue};
use matrix_codeact_runtime::bluegreen_pool::SystemWorkerdSpawner;
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    time::timeout,
};

pub struct WorkerdActorPackExecutor {
    spawner: Arc<SystemWorkerdSpawner>,
    deadline: Duration,
    max_response_bytes: usize,
}

impl WorkerdActorPackExecutor {
    pub fn new(spawner: Arc<SystemWorkerdSpawner>) -> Self {
        Self {
            spawner,
            deadline: Duration::from_secs(10),
            max_response_bytes: 1024 * 1024,
        }
    }
    pub fn with_limits(mut self, deadline: Duration, max_response_bytes: usize) -> Self {
        self.deadline = deadline;
        self.max_response_bytes = max_response_bytes;
        self
    }
}

/// The Pack's process is gone, so nothing evaluated the turn.
#[derive(Debug)]
pub struct WorkerUnreachable(std::io::Error);

impl std::fmt::Display for WorkerUnreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pack worker unreachable: {}", self.0)
    }
}

impl std::error::Error for WorkerUnreachable {}

#[derive(serde::Serialize)]
struct TransitionRequest<'a> {
    /// The host's clock. Not part of the operation's identity.
    now_ms: i64,
    snapshot: &'a ActorSnapshot,
    op_id: &'a str,
    input: &'a Value,
}

impl ActorPackExecutor for WorkerdActorPackExecutor {
    async fn execute(
        &self,
        instance: &PoolInstance,
        snapshot: &ActorSnapshot,
        op_id: &str,
        input: &Value,
    ) -> Result<Value> {
        timeout(self.deadline, async {
            let body = serde_json::to_vec(&TransitionRequest {
                now_ms: super::now_ms(),
                snapshot,
                op_id,
                input,
            })?;
            let mut stream = self
                .spawner
                .connect_instance(instance)
                .await
                .map_err(WorkerUnreachable)?;
            let head = format!(
                "POST /transition HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).await?;
            stream.write_all(&body).await?;
            response(stream, self.max_response_bytes).await
        })
        .await?
    }
}

async fn response(stream: impl AsyncRead + Unpin, limit: usize) -> Result<Value> {
    let mut reader = BufReader::new(stream);
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        ensure!(head.len() < 16384, "oversized worker headers");
        head.push(reader.read_u8().await?);
    }
    let mut lines = std::str::from_utf8(&head[..head.len() - 4])?.split("\r\n");
    let status = lines.next().unwrap_or_default();
    ensure!(
        status.starts_with("HTTP/1.1 200 ") && !status.contains(char::is_control),
        "invalid worker status"
    );
    let mut length = None;
    let mut close = false;
    for line in lines {
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("invalid worker header"))?;
        let key = HeaderName::from_bytes(key.as_bytes())?;
        HeaderValue::from_bytes(value.as_bytes())?;
        let value = value.trim_matches([' ', '\t']);
        match key.as_str() {
            "transfer-encoding" => anyhow::bail!("unsupported transfer encoding"),
            "connection" => {
                ensure!(
                    !close && value.eq_ignore_ascii_case("close"),
                    "invalid connection"
                );
                close = true;
            }
            "content-length" => {
                ensure!(
                    length.is_none() && value.bytes().all(|c| c.is_ascii_digit()),
                    "invalid length"
                );
                let n = value.parse::<usize>()?;
                ensure!(n <= limit, "oversized worker response");
                length = Some(n);
            }
            _ => (),
        }
    }
    ensure!(close || length.is_some(), "missing worker response framing");
    let mut body = Vec::new();
    let bound = length.unwrap_or_else(|| limit.saturating_add(1));
    reader.take(bound as u64).read_to_end(&mut body).await?;
    ensure!(
        body.len() <= limit && length.is_none_or(|n| body.len() == n),
        "invalid worker body length"
    );
    Ok(serde_json::from_slice(&body)?)
}

#[cfg(test)]
#[tokio::test]
async fn strict_response_framing() {
    for field in ["Content-Length: 2", "Connection: close"] {
        let wire = format!("HTTP/1.1 200 OK\r\n{field}\r\n\r\n{{}}");
        assert_eq!(
            response(wire.as_bytes(), 2).await.unwrap(),
            serde_json::json!({})
        );
        assert!(response(wire.as_bytes(), 1).await.is_err());
    }
    for head in [
        "HTTP/1.1 201 OK",
        "HTTP/1.0 200 OK",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked",
        "HTTP/1.1 200 OK\r\nContent-Length: 3",
        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2",
        "HTTP/1.1 200 OK\r\nbad field: x",
    ] {
        let wire = format!("{head}\r\nConnection: close\r\n\r\n{{}}");
        assert!(response(wire.as_bytes(), 10).await.is_err());
    }
}
