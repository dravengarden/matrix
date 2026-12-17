//! Tool-only stdio sessions. One actor owns I/O and the process group; dropping
//! a request or its live connection closes the session rather than replaying it.
use std::io::Write as _;
use std::os::fd::AsRawFd as _;
use std::os::unix::{
    fs::{MetadataExt as _, OpenOptionsExt as _},
    process::CommandExt as _,
};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Semaphore, mpsc, oneshot};

use super::super::{MachinePluginStore, McpInvocation};
use super::McpServerSelection;
use super::era::{self, Probe};
use crate::plugin_process::PluginProcessGroup;

const MAX_FRAME: usize = 1024 * 1024;
static PROCESSES: Semaphore = Semaphore::const_new(8);

/// The message was never written to a server, so sending it to a new process
/// cannot repeat an effect.
#[derive(Debug)]
pub struct NeverSent;

impl std::fmt::Display for NeverSent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MCP process already ended")
    }
}

impl std::error::Error for NeverSent {}

type Reply = oneshot::Sender<Result<Value>>;
struct Request {
    message: Value,
    reply: Reply,
    deadline: tokio::time::Instant,
}

pub struct McpProcess {
    requests: mpsc::Sender<Request>,
}

impl McpProcess {
    pub(super) fn closed(&self) -> bool {
        self.requests.is_closed()
    }

    pub async fn request(&self, message: Value) -> Result<Value> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .try_send(Request {
                message,
                reply,
                deadline: tokio::time::Instant::now() + Duration::from_secs(30),
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Closed(_) => anyhow::Error::new(NeverSent),
                mpsc::error::TrySendError::Full(_) => anyhow::anyhow!("MCP session busy"),
            })?;
        answer.await.context("MCP session ended")?
    }
}

impl MachinePluginStore {
    /// `idle` ends a process that had no request for that long.
    pub async fn open_mcp(
        &self,
        invocation: McpInvocation,
        idle: Option<Duration>,
    ) -> Result<McpProcess> {
        invocation.check()?;
        let permit = PROCESSES.try_acquire().context("MCP process capacity")?;
        let lifecycle = tokio::select! {
            biased;
            () = invocation.ended() => anyhow::bail!("MCP authorization ended"),
            guard = Arc::clone(&self.lifecycle).lock_owned() => guard,
        };
        let ((prepared, executable), lifecycle) = {
            let store = self.clone();
            let binding = invocation.profile().binding.clone();
            let (result, lifecycle) = tokio::task::spawn_blocking(move || {
                let result = (|| -> Result<_> {
                    let prepared = store.prepare_mcp_binding(&binding)?;
                    let executable = std::fs::OpenOptions::new()
                        .read(true)
                        .custom_flags(libc::O_NOFOLLOW)
                        .open(&prepared.server.executable)?;
                    let before = stamp(&executable.metadata()?);
                    // Reverify under the lifecycle fence after opening the executable; the
                    // child executes this descriptor, never a subsequently replaced path.
                    store.prepare_mcp_binding(&binding)?;
                    ensure!(
                        before == stamp(&executable.metadata()?)
                            && before == stamp(&std::fs::metadata(&prepared.server.executable)?),
                        "MCP executable changed during launch"
                    );
                    Ok((prepared, executable))
                })();
                (result, lifecycle)
            })
            .await
            .context("MCP binding preparation task failed")?;
            (result?, lifecycle)
        };
        let mut profile = tempfile::NamedTempFile::new()?;
        profile.write_all(&serde_json::to_vec(invocation.profile())?)?;
        let profile_reader = std::fs::File::open(profile.path())?;
        let launch = Launch {
            arguments: prepared.server.contract.arguments.clone(),
            directory: prepared
                .server
                .executable
                .parent()
                .context("MCP executable has no directory")?
                .to_owned(),
            executable,
            profile: profile_reader,
        };
        invocation.check()?;
        let server = launch.spawn()?;
        drop(lifecycle);
        let (requests, receiver) = mpsc::channel(1);
        tokio::spawn(async move {
            let _permit = permit;
            let connection = Connection {
                launch,
                server,
                protocol: Protocol::Unknown,
            };
            run(invocation, connection, receiver, idle).await;
        });
        Ok(McpProcess { requests })
    }
}

/// The verified generation as open descriptors: a later start executes the
/// same inode and reads the same profile without another lookup by path.
struct Launch {
    executable: std::fs::File,
    profile: std::fs::File,
    arguments: Vec<String>,
    directory: std::path::PathBuf,
}

impl Launch {
    fn spawn(&self) -> Result<Server> {
        // Parent descriptors pin the opened inode without unsafe pre_exec hooks.
        let descriptor =
            |file: &std::fs::File| format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd());
        let mut command = Command::new(descriptor(&self.executable));
        command
            .args(&self.arguments)
            .env_clear()
            .env("COWBOY_MCP_PROFILE", descriptor(&self.profile))
            .current_dir(&self.directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command.as_std_mut().process_group(0);
        let mut child = command.spawn().context("starting signed MCP server")?;
        let group = PluginProcessGroup::new(child.id().context("MCP child has no pid")?);
        Ok(Server {
            input: child.stdin.take().context("MCP stdin missing")?,
            output: BufReader::new(child.stdout.take().context("MCP stdout missing")?),
            group,
            child,
        })
    }
}

struct Server {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    group: PluginProcessGroup,
    child: Child,
}

impl Server {
    async fn stop(self) {
        let Self {
            group, mut child, ..
        } = self;
        drop(group);
        let _ = child.wait().await;
    }

    async fn send(&mut self, message: &Value) -> Result<()> {
        let bytes = serde_json::to_vec(message)?;
        ensure!(bytes.len() < MAX_FRAME, "MCP input too large");
        self.input.write_all(&bytes).await?;
        self.input.write_all(b"\n").await?;
        self.input.flush().await?;
        Ok(())
    }

    async fn call(&mut self, message: &Value) -> Result<Value> {
        self.send(message).await?;
        let mut frame = Vec::new();
        let count = (&mut self.output)
            .take((MAX_FRAME + 1) as u64)
            .read_until(b'\n', &mut frame)
            .await?;
        ensure!(
            count <= MAX_FRAME && frame.last() == Some(&b'\n'),
            "MCP output frame invalid or too large"
        );
        let response: Value = serde_json::from_slice(&frame)?;
        ensure!(
            response["jsonrpc"] == "2.0"
                && response["id"] == message["id"]
                && response.get("method").is_none()
                && (response.get("result").is_some() != response.get("error").is_some()),
            "unexpected MCP response"
        );
        Ok(response)
    }
}

/// How this process is spoken to, settled by the client's `initialize`.
enum Protocol {
    Unknown,
    Handshake,
    /// No handshake: the identity the server reported answers `initialize`.
    Stateless(Value),
}

struct Connection {
    launch: Launch,
    server: Server,
    protocol: Protocol,
}

impl Connection {
    async fn initialize(&mut self, message: &Value, server: &McpServerSelection) -> Result<Value> {
        if matches!(self.protocol, Protocol::Unknown) && !era::known_handshake(server) {
            let probe = era::discover();
            let answer = tokio::time::timeout(era::PROBE_TIMEOUT, self.server.call(&probe)).await;
            if let Ok(Ok(response)) = answer {
                if let Probe::Stateless(identity) = era::classify(&response)? {
                    self.protocol = Protocol::Stateless(identity);
                }
            } else {
                // Silence, an exit or unreadable output: an earlier revision may
                // do any of these, and a late reply must not reach the client.
                let fresh = self.launch.spawn()?;
                std::mem::replace(&mut self.server, fresh).stop().await;
            }
        }
        if let Protocol::Stateless(identity) = &self.protocol {
            return Ok(era::initialized(message, server, identity));
        }
        let response = self.server.call(message).await?;
        self.protocol = Protocol::Handshake;
        if response.get("result").is_some() {
            era::remember_handshake(server);
        }
        Ok(response)
    }

    async fn forward(&mut self, message: &Value, server: &McpServerSelection) -> Result<Value> {
        let stateless = matches!(self.protocol, Protocol::Stateless(_));
        match message["method"].as_str() {
            Some("initialize") => self.initialize(message, server).await,
            Some("notifications/initialized") => {
                if !stateless {
                    self.server.send(message).await?;
                }
                Ok(Value::Null)
            }
            // The stateless revision removed `ping`: the process answers by
            // being alive, and one that ended ends its handle.
            Some("ping") if stateless => {
                let exited = self.server.child.try_wait()?;
                ensure!(exited.is_none(), "MCP server exited");
                Ok(json!({"jsonrpc":"2.0","id":message["id"],"result":{}}))
            }
            _ if stateless => {
                let response = self.server.call(&era::stateless_request(message)).await?;
                era::handshake_response(response)
            }
            _ => self.server.call(message).await,
        }
    }
}

fn stamp(metadata: &std::fs::Metadata) -> (u64, u64, u64, i64, i64, i64, i64) {
    (
        metadata.dev(),
        metadata.ino(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.ctime(),
        metadata.ctime_nsec(),
    )
}

async fn run(
    invocation: McpInvocation,
    mut connection: Connection,
    mut requests: mpsc::Receiver<Request>,
    idle: Option<Duration>,
) {
    loop {
        let expired = async {
            match idle {
                Some(idle) => tokio::time::sleep(idle).await,
                None => std::future::pending().await,
            }
        };
        let request = tokio::select! {
            biased;
            () = invocation.ended() => break,
            request = requests.recv() => match request { Some(request) => request, None => break },
            () = expired => break,
        };
        let Request {
            message,
            mut reply,
            deadline,
        } = request;
        let result = tokio::select! {
            biased;
            () = invocation.ended() => break,
            () = reply.closed() => break,
            () = tokio::time::sleep_until(deadline) => Err(anyhow::anyhow!("MCP request timed out")),
            result = exchange(&mut connection, &message, &invocation.profile().binding) => result,
        };
        if invocation.check().is_err() {
            break;
        }
        let failed = result.is_err();
        if failed {
            requests.close();
        }
        let _ = reply.send(result);
        if failed {
            break;
        }
    }
    requests.close();
    while let Some(request) = requests.recv().await {
        let _ = request.reply.send(Err(NeverSent.into()));
    }
    connection.server.stop().await;
}

async fn exchange(
    connection: &mut Connection,
    message: &Value,
    binding: &crate::mcp_binding::Binding,
) -> Result<Value> {
    let tools = &binding.tools;
    let method = message["method"].as_str().context("missing MCP method")?;
    ensure!(message["jsonrpc"] == "2.0", "invalid MCP version");
    ensure!(
        matches!(
            method,
            "initialize" | "notifications/initialized" | "ping" | "tools/list" | "tools/call"
        ),
        "unsupported MCP method"
    );
    ensure!(
        cowboy::mcp_source_policy::request(binding, message),
        "MCP tool or source not admitted"
    );
    let id = &message["id"];
    ensure!(
        method == "notifications/initialized" || id.is_string() || id.is_i64() || id.is_u64(),
        "invalid MCP request id"
    );
    let mut response = connection.forward(message, &binding.server).await?;
    if method == "notifications/initialized" {
        return Ok(Value::Null);
    }
    if let Some(result) = response.get_mut("result") {
        let result = result.as_object_mut().context("invalid MCP result")?;
        if method == "tools/list" {
            result
                .get_mut("tools")
                .and_then(Value::as_array_mut)
                .context("invalid MCP tools list")?
                .retain(|tool| {
                    tool["name"]
                        .as_str()
                        .is_some_and(|name| tools.iter().any(|allowed| allowed == name))
                });
        }
        if method == "initialize" {
            result.insert("capabilities".into(), json!({"tools":{}}));
        }
    }
    ensure!(
        cowboy::mcp_source_policy::delivery(binding, &response),
        "MCP source not admitted"
    );
    Ok(response)
}
