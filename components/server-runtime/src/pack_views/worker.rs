//! A frozen module can be shared. The spawner, listener, process and isolate
//! live for one call only. Dropping the future also drops the kill-on-drop child.
use super::{BODY, DEADLINE, Unavailable};
use matrix_codeact_runtime::bluegreen_pool::{
    FrozenWorker, PoolBackend, PoolColor, PoolGenerationSpec, PoolInstance, SystemMultithreadProbe,
    SystemWorkerdSpawner, WorkerdCommandBuilder, WorkerdLaunchConfig,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};

const MAX_MEMORY_MB: u32 = 64;
const MAX_MODULE: usize = 300 * 1024;

pub(super) struct Worker {
    binary: PathBuf,
    generation: Arc<PoolGenerationSpec>,
    frozen: FrozenWorker,
}

impl Worker {
    pub(super) async fn prepare(
        binary: &Path,
        module: String,
        memory_mb: u32,
    ) -> Result<Self, Unavailable> {
        if module.is_empty()
            || module.len() > MAX_MODULE
            || !(1..=MAX_MEMORY_MB).contains(&memory_mb)
        {
            return Err(Unavailable::default());
        }
        let binary = tokio::fs::canonicalize(binary)
            .await
            .map_err(Unavailable::caused_by)?;
        let probe = SystemMultithreadProbe::new(&binary)
            .await
            .map_err(Unavailable::caused_by)?;
        let digest = crate::digest::hex_sha256(module.as_bytes());
        let generation = Arc::new(PoolGenerationSpec {
            generation_id: digest.clone(),
            bundle_cas_digest: digest,
            skills_manifest_cas_digest: crate::digest::hex_sha256(b"[]"),
            mcp_bindings_cas_digest: crate::digest::hex_sha256(b"{}"),
            memory_mb,
            drain_timeout: Duration::ZERO,
            preflight_timeout: DEADLINE,
            extra_args: vec![],
        });
        let frozen = probe
            .compile_module(module, memory_mb)
            .await
            .map_err(Unavailable::caused_by)?;
        Ok(Self {
            binary,
            generation,
            frozen,
        })
    }

    pub(super) async fn run(&self, body: &[u8]) -> Result<Vec<u8>, Unavailable> {
        let probe = SystemMultithreadProbe::new(&self.binary)
            .await
            .map_err(Unavailable::caused_by)?;
        let instance = PoolInstance {
            generation: self.generation.clone(),
            color: PoolColor::Blue,
            launch_id: 1,
        };
        let command = WorkerdCommandBuilder(&probe)
            .build(&WorkerdLaunchConfig {
                generation: &self.generation,
                max_memory_mb: MAX_MEMORY_MB,
            })
            .map_err(Unavailable::caused_by)?;
        let key = self.generation.bundle_cas_digest.clone();
        let spawner = SystemWorkerdSpawner::new(probe, [(key, self.frozen.clone())].into());
        spawner
            .spawn_candidate(&instance, &command)
            .await
            .map_err(Unavailable::caused_by)?;
        spawner
            .preflight_health(&instance)
            .await
            .map_err(Unavailable::caused_by)?;
        let mut stream = spawner
            .connect_instance(&instance)
            .await
            .map_err(Unavailable::caused_by)?;
        let head = format!(
            "POST /view HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream
            .write_all(head.as_bytes())
            .await
            .map_err(Unavailable::caused_by)?;
        stream
            .write_all(body)
            .await
            .map_err(Unavailable::caused_by)?;
        response(stream).await
    }
}

// Only accept the fixed JSON responses from workerd. Never follow a redirect,
// decode a compressed body or allocate according to an untrusted length.
pub(super) async fn response(stream: impl AsyncRead + Unpin) -> Result<Vec<u8>, Unavailable> {
    let mut reader = BufReader::new(stream);
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() == 16384 {
            return Err(Unavailable::default());
        }
        head.push(reader.read_u8().await.map_err(Unavailable::caused_by)?);
    }
    let mut lines = std::str::from_utf8(&head[..head.len() - 4])
        .map_err(Unavailable::caused_by)?
        .split("\r\n");
    if !lines.next().is_some_and(|s| s.starts_with("HTTP/1.1 200 ")) {
        return Err(Unavailable::default());
    }
    let mut length = None;
    let mut close = false;
    for line in lines {
        let (name, value) = line.split_once(':').ok_or_else(Unavailable::default)?;
        let name =
            axum::http::HeaderName::from_bytes(name.as_bytes()).map_err(Unavailable::caused_by)?;
        axum::http::HeaderValue::from_str(value).map_err(Unavailable::caused_by)?;
        let value = value.trim();
        match name.as_str() {
            "transfer-encoding" | "content-encoding" => return Err(Unavailable::default()),
            "connection" if !close && value.eq_ignore_ascii_case("close") => close = true,
            "content-length" if length.is_none() && value.bytes().all(|c| c.is_ascii_digit()) => {
                let size = value.parse::<usize>().map_err(Unavailable::caused_by)?;
                if size > BODY {
                    return Err(Unavailable::default());
                }
                length = Some(size);
            }
            "content-length" | "connection" => return Err(Unavailable::default()),
            _ => {}
        }
    }
    if length.is_none() && !close {
        return Err(Unavailable::default());
    }
    let mut body = Vec::new();
    reader
        .take(length.unwrap_or(BODY + 1) as u64)
        .read_to_end(&mut body)
        .await
        .map_err(Unavailable::caused_by)?;
    if body.len() > BODY || length.is_some_and(|size| size != body.len()) {
        return Err(Unavailable::default());
    }
    Ok(body)
}
