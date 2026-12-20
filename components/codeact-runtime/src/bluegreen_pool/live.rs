//! Linux workerd backend. The admitting caller supplies immutable modules
//! keyed by their verified bundle CAS digest. Only this backend builds the
//! config, so a module cannot override the memory limit or socket.
use super::*;
use rustix::fs::{MemfdFlags, memfd_create};
use rustix::process::{Pid, Signal, kill_process};
use std::collections::HashMap;
use std::io::{self, Seek, Write};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, ChildStdout, Command};

const TOOL_TIMEOUT: Duration = Duration::from_secs(10);
const STOP_GRACE: Duration = Duration::from_secs(2);

/// Resolve the trusted runtime path once. The builder checks advertised
/// support, then preflight checks effective threading on every child.
pub struct SystemMultithreadProbe {
    binary: PathBuf,
    supported: bool,
}

impl SystemMultithreadProbe {
    pub async fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let binary = tokio::fs::canonicalize(path).await?;
        let help = timeout(
            TOOL_TIMEOUT,
            Command::new(&binary)
                .env_clear()
                .args(["serve", "--help"])
                .kill_on_drop(true)
                .output(),
        )
        .await??;
        let supported = help.status.success()
            && String::from_utf8_lossy(&help.stdout)
                .lines()
                .any(|line| line.split_whitespace().next() == Some("--multithreaded"));
        Ok(Self { binary, supported })
    }

    /// Compile the exact source once for both promotion and rollback.
    pub async fn compile_module(&self, source: String, memory_mb: u32) -> io::Result<FrozenWorker> {
        if !(1..=3584).contains(&memory_mb) {
            return Err(io::Error::other(PoolError::InvalidMemory));
        }
        let config = tokio::task::spawn_blocking(move || {
            let module = serde_json::to_string(&source)?;
            let config = format!(
                r#"using Workerd = import "/workerd/workerd.capnp";
const config :Workerd.Config = (
  services = [
    (name = "pack", worker = (
      modules = [(name = "main.js", esModule = {module})],
      compatibilityDate = "2026-10-01",
      limits = (memoryMb = {memory_mb}),
      globalOutbound = "none",
    )),
    (name = "none", network = (allow = [])),
  ],
  sockets = [(name = "http", address = "127.0.0.1:0", http = (), service = "pack")],
);"#
            );
            input_file("pack.capnp", config.as_bytes())
        })
        .await??;
        // The text compiler requires a filename. A private anonymous file
        // avoids mutable paths and leaves no staging files after cancellation.
        let output = timeout(
            TOOL_TIMEOUT,
            Command::new(&self.binary)
                .env_clear()
                .args(["compile", "--config-only", "/proc/self/fd/0"])
                .stdin(config)
                .kill_on_drop(true)
                .output(),
        )
        .await??;
        if !output.status.success() || output.stdout.is_empty() {
            return Err(io::Error::other(format!(
                "workerd compile {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        Ok(FrozenWorker {
            binary: output.stdout.into(),
            memory_mb,
        })
    }
}

fn input_file(name: &str, data: &[u8]) -> io::Result<Stdio> {
    let mut file = std::fs::File::from(memfd_create(name, MemfdFlags::CLOEXEC)?);
    file.write_all(data)?;
    file.rewind()?;
    Ok(file.into())
}

impl MultithreadProbe for SystemMultithreadProbe {
    fn supports_multithreaded(&self) -> bool {
        self.supported
    }
}

pub struct FrozenWorker {
    binary: Arc<[u8]>,
    memory_mb: u32,
}

struct Launch {
    child: Child,
    generation: Arc<PoolGenerationSpec>,
    address: Option<SocketAddrV4>,
}

pub struct SystemWorkerdSpawner {
    probe: SystemMultithreadProbe,
    workers: HashMap<String, FrozenWorker>,
    launches: AsyncMutex<HashMap<u64, Launch>>,
}

impl SystemWorkerdSpawner {
    pub fn new(probe: SystemMultithreadProbe, workers: HashMap<String, FrozenWorker>) -> Self {
        Self {
            probe,
            workers,
            launches: AsyncMutex::default(),
        }
    }

    async fn address(&self, instance: &PoolInstance) -> io::Result<SocketAddrV4> {
        let mut launches = self.launches.lock().await;
        let launch = launches
            .get_mut(&instance.launch_id)
            .filter(|launch| Arc::ptr_eq(&launch.generation, &instance.generation))
            .ok_or_else(|| io::Error::other("retired or foreign launch"))?;
        if launch.child.try_wait()?.is_some() {
            return Err(io::Error::other("workerd exited"));
        }
        launch
            .address
            .ok_or_else(|| io::Error::other("workerd not ready"))
    }
}

impl PoolSupervisor<SystemWorkerdSpawner> {
    /// Keep the lease through the last response byte. Recheck after connect
    /// in case forced retirement released the port while connecting.
    pub async fn connect(&self, lease: &InFlightLease) -> io::Result<TcpStream> {
        let address = self.backend.address(lease.instance()).await?;
        let stream = TcpStream::connect(address).await?;
        self.backend.address(lease.instance()).await?;
        Ok(stream)
    }
}

impl MultithreadProbe for SystemWorkerdSpawner {
    fn supports_multithreaded(&self) -> bool {
        self.probe.supports_multithreaded()
    }
}

impl PoolBackend for SystemWorkerdSpawner {
    async fn spawn_candidate(
        &self,
        instance: &PoolInstance,
        command: &WorkerdCommandSpec,
    ) -> Result<(), String> {
        let generation = &instance.generation;
        let spec = WorkerdCommandBuilder(self)
            .loopback(generation, command)
            .map_err(|e| e.to_string())?;
        let worker = self
            .workers
            .get(&generation.bundle_cas_digest)
            .ok_or("missing frozen worker")?;
        if worker.memory_mb != spec.memory_mb {
            return Err(PoolError::InvalidMemory.to_string());
        }
        let binary = worker.binary.clone();
        let stdin = tokio::task::spawn_blocking(move || input_file("pack.bin", &binary))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let mut launches = self.launches.lock().await;
        let std::collections::hash_map::Entry::Vacant(slot) = launches.entry(instance.launch_id)
        else {
            return Err("duplicate workerd launch".into());
        };
        let child = Command::new(&self.probe.binary)
            .env_clear()
            .envs(spec.env)
            .args(spec.args)
            .stdin(stdin)
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| e.to_string())?;
        slot.insert(Launch {
            child,
            generation: generation.clone(),
            address: None,
        });
        Ok(())
    }

    async fn preflight_health(&self, instance: &PoolInstance) -> Result<(), String> {
        let (pid, control) = {
            let mut launches = self.launches.lock().await;
            let launch = launches
                .get_mut(&instance.launch_id)
                .ok_or("missing candidate")?;
            (
                launch.child.id().ok_or("workerd exited")?,
                launch.child.stdout.take().ok_or("missing control pipe")?,
            )
        };
        // PoolSupervisor bounds this whole future, including the listen event.
        let address = check_candidate(pid, control)
            .await
            .map_err(|e| e.to_string())?;
        let mut launches = self.launches.lock().await;
        let launch = launches
            .get_mut(&instance.launch_id)
            .ok_or("missing candidate")?;
        if let Some(status) = launch.child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("workerd exited during preflight: {status}"));
        }
        launch.address = Some(address);
        Ok(())
    }

    async fn terminate_instance(&self, instance: &PoolInstance) {
        let launch = self.launches.lock().await.remove(&instance.launch_id);
        if let Some(mut launch) = launch {
            let child = &mut launch.child;
            if let Some(pid) = child.id().and_then(|id| Pid::from_raw(id as i32))
                && kill_process(pid, Signal::TERM).is_ok()
                && matches!(timeout(STOP_GRACE, child.wait()).await, Ok(Ok(_)))
            {
                return;
            }
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
    }
}

async fn check_candidate(pid: u32, control: ChildStdout) -> io::Result<SocketAddrV4> {
    let mut event = String::new();
    BufReader::new(control.take(1024))
        .read_line(&mut event)
        .await?;
    let listen: serde_json::Value = serde_json::from_str(&event)?;
    let port = listen["port"]
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .filter(|&port| port != 0 && listen["event"] == "listen" && listen["socket"] == "http")
        .ok_or_else(|| io::Error::other("invalid workerd listen event"))?;
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let mut stream = TcpStream::connect(address).await?;
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await?;
    let mut status = String::new();
    BufReader::new(stream.take(1024))
        .read_line(&mut status)
        .await?;
    if !status.starts_with("HTTP/1.1 200 ") || !status.ends_with("\r\n") {
        return Err(io::Error::other("workerd /healthz did not return HTTP 200"));
    }
    // Pinned workerd can accept the flag and still serve single-threaded
    // under CPU/memory constraints. V8 helper threads do not count.
    let mut tasks = tokio::fs::read_dir(format!("/proc/{pid}/task")).await?;
    let mut workers = 0;
    while let Some(task) = tasks.next_entry().await? {
        if let Ok(name) = tokio::fs::read_to_string(task.path().join("comm")).await
            && name.starts_with("workerd-worker-")
        {
            workers += 1;
            if workers >= 2 {
                return Ok(address);
            }
        }
    }
    Err(io::Error::other(PoolError::MultithreadedUnavailable))
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
