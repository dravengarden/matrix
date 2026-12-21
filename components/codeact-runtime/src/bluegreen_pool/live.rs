//! Linux workerd backend. The admitting caller supplies immutable modules
//! keyed by their verified bundle CAS digest. Only this backend builds the
//! config, so a module cannot override the memory limit or socket.
use super::*;
use rustix::fs::{MemfdFlags, memfd_create};
use rustix::process::{Pid, Signal, kill_process};
use std::collections::HashMap;
use std::io::{self, Seek, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};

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
            let module = capnp_text(&source);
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

// Cap'n Proto accepts two-digit hex escapes for control bytes, unlike
// JSON's Unicode escapes. Preserve non-ASCII source text verbatim.
fn capnp_text(source: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(source.len() + 2);
    text.push('"');
    for ch in source.chars() {
        match ch {
            '"' => text.push_str("\\\""),
            '\\' => text.push_str("\\\\"),
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            '\x08' => text.push_str("\\b"),
            '\x0c' => text.push_str("\\f"),
            c if c.is_ascii_control() => {
                text.push_str("\\x");
                text.push(HEX[c as usize >> 4] as char);
                text.push(HEX[c as usize & 15] as char);
            }
            c => text.push(c),
        }
    }
    text.push('"');
    text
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

#[derive(Clone, PartialEq)]
pub struct FrozenWorker {
    binary: Arc<[u8]>,
    memory_mb: u32,
}

// Launch holds the allocation alive. A rollback can reuse the generation
// within one supervisor, but always gets a new local launch ID.
fn launch_key(instance: &PoolInstance) -> (usize, u64) {
    (
        Arc::as_ptr(&instance.generation) as usize,
        instance.launch_id,
    )
}

struct Launch {
    child: Child,
    generation: Arc<PoolGenerationSpec>,
    address: SocketAddr,
    config: Option<crate::PrivateDirectory>,
}

struct Registration {
    worker: FrozenWorker,
    owners: usize,
}
pub struct SystemWorkerdSpawner {
    probe: SystemMultithreadProbe,
    workers: Mutex<HashMap<(String, u32), Registration>>,
    launches: AsyncMutex<HashMap<(usize, u64), Launch>>,
}

impl SystemWorkerdSpawner {
    pub fn new(probe: SystemMultithreadProbe, workers: HashMap<String, FrozenWorker>) -> Self {
        Self {
            probe,
            workers: Mutex::new(
                workers
                    .into_iter()
                    .map(|(digest, worker)| {
                        (
                            (digest, worker.memory_mb),
                            Registration { worker, owners: 1 },
                        )
                    })
                    .collect(),
            ),
            launches: AsyncMutex::default(),
        }
    }

    pub async fn register_worker(
        &self,
        bundle_cas_digest: String,
        source: String,
        memory_mb: u32,
    ) -> io::Result<()> {
        use std::collections::hash_map::Entry;
        if bundle_cas_digest.trim().is_empty() {
            return Err(io::Error::other("empty bundle digest"));
        }
        let worker = self.probe.compile_module(source, memory_mb).await?;
        let mut workers = self.workers.lock().unwrap();
        match workers.entry((bundle_cas_digest, memory_mb)) {
            Entry::Occupied(mut slot) => {
                if slot.get().worker != worker {
                    return Err(io::Error::other("conflicting frozen worker"));
                }
                slot.get_mut().owners += 1;
            }
            Entry::Vacant(slot) => {
                slot.insert(Registration { worker, owners: 1 });
            }
        }
        Ok(())
    }

    /// Release one registration. A different pool or generation may still
    /// own the same compiled configuration.
    pub fn unregister_worker(&self, bundle_cas_digest: &str, memory_mb: u32) {
        let mut workers = self.workers.lock().unwrap();
        let key = (bundle_cas_digest.to_owned(), memory_mb);
        if let Some(entry) = workers.get_mut(&key) {
            entry.owners -= 1;
            if entry.owners == 0 {
                workers.remove(&key);
            }
        }
    }

    pub async fn connect_instance(&self, instance: &PoolInstance) -> io::Result<TcpStream> {
        let address = self.address(instance).await?;
        let stream = TcpStream::connect(address).await?;
        self.address(instance).await?;
        Ok(stream)
    }

    async fn address(&self, instance: &PoolInstance) -> io::Result<SocketAddr> {
        let mut launches = self.launches.lock().await;
        let launch = launches
            .get_mut(&launch_key(instance))
            .filter(|launch| Arc::ptr_eq(&launch.generation, &instance.generation))
            .ok_or_else(|| io::Error::other("retired or foreign launch"))?;
        if launch.child.try_wait()?.is_some() {
            return Err(io::Error::other("workerd exited"));
        }
        Ok(launch.address)
    }
}

impl PoolSupervisor<SystemWorkerdSpawner> {
    /// Keep the lease through the last response byte. Recheck after connect
    /// in case forced retirement released the port while connecting.
    pub async fn connect(&self, lease: &InFlightLease) -> io::Result<TcpStream> {
        self.backend.connect_instance(lease.instance()).await
    }
}

impl MultithreadProbe for SystemWorkerdSpawner {
    fn supports_multithreaded(&self) -> bool {
        self.probe.supports_multithreaded()
    }
}

impl MultithreadProbe for Arc<SystemWorkerdSpawner> {
    fn supports_multithreaded(&self) -> bool {
        self.as_ref().supports_multithreaded()
    }
}
impl PoolBackend for Arc<SystemWorkerdSpawner> {
    async fn is_instance_alive(&self, instance: &PoolInstance) -> bool {
        self.as_ref().is_instance_alive(instance).await
    }

    async fn spawn_candidate(
        &self,
        instance: &PoolInstance,
        command: &WorkerdCommandSpec,
    ) -> Result<(), String> {
        self.as_ref().spawn_candidate(instance, command).await
    }
    async fn preflight_health(&self, instance: &PoolInstance) -> Result<(), String> {
        self.as_ref().preflight_health(instance).await
    }
    async fn terminate_instance(&self, instance: &PoolInstance) {
        self.as_ref().terminate_instance(instance).await
    }
}

impl PoolBackend for SystemWorkerdSpawner {
    async fn is_instance_alive(&self, instance: &PoolInstance) -> bool {
        self.address(instance).await.is_ok()
    }

    async fn spawn_candidate(
        &self,
        instance: &PoolInstance,
        command: &WorkerdCommandSpec,
    ) -> Result<(), String> {
        let generation = &instance.generation;
        let binary = self
            .workers
            .lock()
            .unwrap()
            .get(&(generation.bundle_cas_digest.clone(), generation.memory_mb))
            .map(|entry| entry.worker.binary.clone())
            .ok_or("missing frozen worker")?;
        let config = tokio::task::spawn_blocking(move || {
            let dir = crate::private_directory()?;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(dir.0.join("pack.bin"))?
                .write_all(&binary)?;
            io::Result::Ok(dir)
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
        let spec = WorkerdCommandBuilder(self)
            .loopback(generation, command, &config.0.join("pack.bin"))
            .map_err(|e| e.to_string())?;
        // Keep the port reserved through exec. Module logs are never a
        // control channel, even when emitted before the first request.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|e| e.to_string())?
            .into_std()
            .map_err(|e| e.to_string())?;
        let address = listener.local_addr().map_err(|e| e.to_string())?;
        let mut launches = self.launches.lock().await;
        let std::collections::hash_map::Entry::Vacant(slot) = launches.entry(launch_key(instance))
        else {
            return Err("duplicate workerd launch".into());
        };
        let child = Command::new(&self.probe.binary)
            .env_clear()
            .envs(spec.env)
            .args(spec.args)
            .stdin(Stdio::from(OwnedFd::from(listener)))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| e.to_string())?;
        slot.insert(Launch {
            child,
            generation: generation.clone(),
            address,
            config: Some(config),
        });
        Ok(())
    }

    async fn preflight_health(&self, instance: &PoolInstance) -> Result<(), String> {
        // Keep the private file until workerd has read it or this
        // preflight is cancelled. Never hold the map lock across HTTP.
        let config = self
            .launches
            .lock()
            .await
            .get_mut(&launch_key(instance))
            .filter(|launch| Arc::ptr_eq(&launch.generation, &instance.generation))
            .and_then(|launch| launch.config.take())
            .ok_or("missing candidate config")?;
        let result = self.check_candidate(instance).await;
        tokio::task::spawn_blocking(move || drop(config))
            .await
            .map_err(|e| e.to_string())?;
        result.map_err(|e| e.to_string())
    }

    async fn terminate_instance(&self, instance: &PoolInstance) {
        let launch = {
            let mut launches = self.launches.lock().await;
            if !launches
                .get(&launch_key(instance))
                .is_some_and(|launch| Arc::ptr_eq(&launch.generation, &instance.generation))
            {
                return;
            }
            launches.remove(&launch_key(instance))
        };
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

impl SystemWorkerdSpawner {
    async fn check_candidate(&self, instance: &PoolInstance) -> io::Result<()> {
        // The listener already queues connections during startup. Only
        // retry a refused connection while the exact child is still alive.
        // PoolSupervisor bounds the entire exchange by preflight_timeout.
        loop {
            let address = self.address(instance).await?;
            match health(address).await {
                Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                result => break result?,
            }
        }
        let pid = self
            .launches
            .lock()
            .await
            .get(&launch_key(instance))
            .filter(|launch| Arc::ptr_eq(&launch.generation, &instance.generation))
            .and_then(|launch| launch.child.id())
            .ok_or_else(|| io::Error::other("workerd exited"))?;
        check_threads(pid).await?;
        self.address(instance).await?;
        Ok(())
    }
}

async fn health(address: SocketAddr) -> io::Result<()> {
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
    Ok(())
}

async fn check_threads(pid: u32) -> io::Result<()> {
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
                return Ok(());
            }
        }
    }
    Err(io::Error::other(PoolError::MultithreadedUnavailable))
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
