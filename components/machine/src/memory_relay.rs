//! Memory for sessions on any Machine.
//!
//! Each Machine serves a loopback HTTP endpoint that speaks the memory
//! backend's own routes, so Provider adapters and native MCP clients need no
//! special transport. A request carries a per-session token and travels over
//! the authenticated Controller channel to the home Machine that owns the
//! backend, so memory uses the route that Machine already has and no other
//! Machine holds a backend credential.
//!
//! Memory is never required: every failure here is an ordinary 503, and a lost
//! uplink fails what is waiting at once. Nothing is queued or replayed; a
//! client that must keep evidence owns its own outbox.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Weak};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response as HttpResponse};
use parking_lot::Mutex;
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::machine_protocol::MachineEvent;
use crate::machine_protocol::memory_relay::{
    Identity, MAX_BODY_BYTES, MCP_HEADERS, Request, Response, UNAVAILABLE,
};
use crate::provider_account::SessionAgentKey;

/// A `/v1` request is part of a turn; MCP tools may run a bounded program.
const TURN_DEADLINE: Duration = Duration::from_secs(8);
const TOOL_DEADLINE: Duration = Duration::from_secs(30);
const HOME_CONNECT: Duration = Duration::from_secs(2);
/// Excess requests are refused, never queued behind a slow link.
const MAX_IN_FLIGHT: usize = 32;
const TOKEN_PREFIX: &str = "cbm1";
const BIND_ATTEMPTS: u32 = 10;
const BIND_RETRY: Duration = Duration::from_millis(200);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Persisted {
    port: u16,
    secret: String,
}

/// Collision-free cache key components for `McpDiscovery`, ensuring two
/// memory instances or capability generations serving the same path never
/// alias each other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveryScope {
    pub home_instance_id: String,
    pub serving_version_digest: String,
    pub surface_id: String,
    pub capability_scope_digest: String,
}

impl Default for DiscoveryScope {
    fn default() -> Self {
        Self {
            home_instance_id: "default".to_owned(),
            serving_version_digest: "default".to_owned(),
            surface_id: "direct_v2".to_owned(),
            capability_scope_digest: "default".to_owned(),
        }
    }
}

/// The backend's latest discovery answers. An MCP client gives up on a server
/// that fails while it starts, for the rest of its session; answering discovery
/// here means a session started during an outage gets its tools when the
/// backend returns. Only protocol metadata is kept, never memory or identity.
#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
struct McpDiscovery(HashMap<String, Value>);

fn discovery_key_scoped(path: &str, scope: &DiscoveryScope, message: &Value) -> Option<String> {
    let base = match message["method"].as_str()? {
        "initialize" => format!(
            "initialize:{}",
            message["params"]["protocolVersion"].as_str()?
        ),
        method @ ("tools/list" | "resources/list" | "server/discover") => method.to_owned(),
        _ => return None,
    };
    let is_default_scope = scope.home_instance_id == "default"
        && scope.serving_version_digest == "default"
        && scope.capability_scope_digest == "default";
    if is_default_scope {
        Some(format!("{path}:{}:{base}", scope.surface_id))
    } else {
        Some(format!(
            "v2:{}:{}:{}:{}:{base}",
            scope.home_instance_id,
            scope.serving_version_digest,
            scope.surface_id,
            scope.capability_scope_digest
        ))
    }
}

impl McpDiscovery {
    /// Keep a successful answer; report whether it changed.
    fn learn_scoped(
        &mut self,
        path: &str,
        scope: &DiscoveryScope,
        request: &Value,
        reply: &str,
    ) -> bool {
        let Some(key) = discovery_key_scoped(path, scope, request) else {
            return false;
        };
        let Ok(reply) = serde_json::from_str::<Value>(reply) else {
            return false;
        };
        let result = &reply["result"];
        if result.is_null() || self.0.get(&key) == Some(result) {
            return false;
        }
        self.0.insert(key, result.clone());
        true
    }

    fn learn(&mut self, path: &str, request: &Value, reply: &str) -> bool {
        path == "/mcp" && self.learn_scoped(path, &DiscoveryScope::default(), request, reply)
    }

    /// Stand in for an unavailable backend during client startup.
    fn answer_scoped(
        &self,
        path: &str,
        scope: &DiscoveryScope,
        request: &Value,
    ) -> Option<Response> {
        let id = &request["id"];
        let method = request["method"].as_str()?;
        if method.starts_with("notifications/") {
            return Some(Response {
                status: 202,
                body: String::new(),
            });
        }
        if let Some(key) = discovery_key_scoped(path, scope, request)
            && let Some(result) = self.0.get(&key)
        {
            return Some(Response {
                status: 200,
                body: json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string(),
            });
        }
        // Without cached discovery, let clients fall back to initialize.
        if method == "server/discover" {
            return Some(Response {
                status: 400,
                body: json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": -32601, "message": "Method not found"},
                })
                .to_string(),
            });
        }
        None
    }

    fn answer(&self, path: &str, request: &Value) -> Option<Response> {
        if path != "/mcp" {
            return None;
        }
        self.answer_scoped(path, &DiscoveryScope::default(), request)
    }

    /// Immediately evict all cached discovery entries (e.g., on capability
    /// revocation, serving version digest rotation, or active safety fence).
    fn invalidate_all(&mut self) {
        self.0.clear();
    }
}

struct RelayLink {
    id: u64,
    protocol: u16,
    events: mpsc::UnboundedSender<MachineEvent>,
}

pub struct MemoryRelay {
    discovery: Mutex<McpDiscovery>,
    discovery_path: PathBuf,
    sessions_dir: PathBuf,
    session_mcp_paths: Mutex<HashMap<String, Option<String>>>,
    endpoint: String,
    secret: String,
    outbox: PathBuf,
    uplink: Mutex<Option<RelayLink>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Response>>>,
    next: AtomicU64,
    instance: String,
    capacity: Semaphore,
}

/// Keeps one Controller connection attached. Dropping it fails every request
/// still waiting for that connection's reply.
pub struct Uplink {
    relay: Weak<MemoryRelay>,
    id: u64,
}

impl Drop for Uplink {
    fn drop(&mut self) {
        let Some(relay) = self.relay.upgrade() else {
            return;
        };
        let mut uplink = relay.uplink.lock();
        if uplink.as_ref().is_some_and(|link| link.id == self.id) {
            *uplink = None;
            drop(uplink);
            relay.pending.lock().clear();
        }
    }
}

fn random_hex<const N: usize>() -> String {
    let mut entropy = [0u8; N];
    rand::rngs::OsRng.fill_bytes(&mut entropy);
    entropy.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A retained worker keeps the endpoint and token it was launched with, so
/// both survive a Machine restart.
fn load_or_create(path: &Path) -> Result<Persisted> {
    if let Ok(bytes) = std::fs::read(path) {
        if let Ok(persisted) = serde_json::from_slice::<Persisted>(&bytes)
            && persisted.secret.len() == 64
        {
            return Ok(persisted);
        }
        tracing::warn!("replacing an unreadable memory relay record");
    }
    Ok(Persisted {
        port: 0,
        secret: random_hex::<32>(),
    })
}

fn store(path: &Path, persisted: &Persisted) -> Result<()> {
    let partial = path.with_extension(format!("{}.partial", std::process::id()));
    let _ = std::fs::remove_file(&partial);
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&partial)?;
    serde_json::to_writer(&file, persisted)?;
    file.sync_all()?;
    std::fs::rename(&partial, path)?;
    Ok(())
}

/// The previous process may still hold the port for a moment during a restart.
async fn bind(port: u16) -> Result<tokio::net::TcpListener> {
    let mut last = None;
    for _ in 0..BIND_ATTEMPTS {
        match tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
            Ok(listener) => return Ok(listener),
            Err(error) if port != 0 => {
                last = Some(error);
                tokio::time::sleep(BIND_RETRY).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
    // Retained sessions lose memory until they reload; new ones are fine.
    tracing::warn!(error = ?last, port, "memory relay port is unavailable");
    Ok(tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?)
}

impl MemoryRelay {
    pub async fn start(state_dir: &Path) -> Result<Arc<Self>> {
        let root = crate::machine_state::canonical_root(state_dir)?;
        Self::start_at_root(&root).await
    }

    pub(crate) async fn start_at_root(state_dir: &Path) -> Result<Arc<Self>> {
        let directory = state_dir.join("extensions");
        std::fs::create_dir_all(&directory)?;
        let record = directory.join("memory-relay.json");
        let mut persisted = load_or_create(&record)?;
        let listener = bind(persisted.port).await?;
        persisted.port = listener.local_addr()?.port();
        store(&record, &persisted)?;
        let discovery_path = directory.join("zion-mcp-discovery.json");
        let discovery = std::fs::read(&discovery_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let relay = Arc::new(Self {
            discovery: Mutex::new(discovery),
            discovery_path,
            sessions_dir: directory.join("sessions"),
            session_mcp_paths: Mutex::new(HashMap::new()),
            endpoint: format!("http://127.0.0.1:{}", persisted.port),
            secret: persisted.secret,
            outbox: directory.join("memory-outbox"),
            uplink: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            instance: random_hex::<4>(),
            capacity: Semaphore::new(MAX_IN_FLIGHT),
        });
        let router = Router::new()
            .fallback(serve)
            .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
            .with_state(Arc::clone(&relay));
        tokio::spawn(async move {
            if let Err(error) = axum::serve(listener, router).await {
                tracing::warn!(%error, "memory relay stopped");
            }
        });
        Ok(relay)
    }

    fn proof(&self, session: &str) -> String {
        format!(
            "{:x}",
            Sha256::digest(format!("{TOKEN_PREFIX}:{}:{session}", self.secret))
        )
    }

    fn agent_token(&self, key: &SessionAgentKey) -> String {
        if key.agent_no() == 1 {
            return format!(
                "{TOKEN_PREFIX}.{}.{}",
                key.session_id(),
                self.proof(key.session_id())
            );
        }
        let scope = format!("{}:{}", key.agent_no(), key.session_id());
        format!(
            "cbm2.{}.{}.{}",
            key.agent_no(),
            key.session_id(),
            self.proof(&scope)
        )
    }

    /// A retained token names its original agent, never the current pointer.
    fn authenticate_agent(&self, token: &str) -> Option<SessionAgentKey> {
        let (number, scope, proof_scope) = if let Some(legacy) = token.strip_prefix("cbm1.") {
            let (session, proof) = legacy.rsplit_once('.')?;
            (1, (session, proof), session.to_owned())
        } else {
            let (number, rest) = token.strip_prefix("cbm2.")?.split_once('.')?;
            let number: u32 = number.parse().ok()?;
            if number <= 1 {
                return None;
            }
            let (session, proof) = rest.rsplit_once('.')?;
            (number, (session, proof), format!("{number}:{session}"))
        };
        let (session, proof) = scope;
        (Sha256::digest(proof) == Sha256::digest(self.proof(&proof_scope)))
            .then(|| SessionAgentKey::new(session, number))
    }

    #[cfg(test)]
    fn token(&self, session: &str) -> String {
        self.agent_token(&SessionAgentKey::new(session, 1))
    }

    #[cfg(test)]
    fn authenticate(&self, token: &str) -> Option<String> {
        self.authenticate_agent(token)
            .map(|key| key.session_id().to_owned())
    }

    #[cfg(test)]
    pub fn session_access(&self, session: &str) -> Value {
        self.agent_access(&SessionAgentKey::new(session, 1))
    }

    /// What a session's descriptor needs to use this relay.
    #[must_use]
    pub fn agent_access(&self, key: &SessionAgentKey) -> Value {
        let state_dir = if key.agent_no() == 1 {
            self.outbox.join(key.session_id())
        } else {
            self.outbox
                .join("session-agents")
                .join(key.session_id())
                .join(key.agent_no().to_string())
        };
        json!({
            "endpoint": self.endpoint,
            "token": self.agent_token(key),
            "state_dir": state_dir,
        })
    }

    /// Normalize retained direct descriptors to Zion's only MCP path.
    /// Keep the retired Blitz binding solely to refuse it, never to route it.
    pub fn register_session_mcp_path(&self, session: &str, mcp_path: Option<&str>) {
        let bound = mcp_path.and_then(retained_mcp_path).map(str::to_owned);
        self.session_mcp_paths
            .lock()
            .insert(session.to_owned(), bound);
    }

    fn bound_mcp_path(&self, session: &str) -> Option<String> {
        if let Some(cached) = self.session_mcp_paths.lock().get(session) {
            return cached.clone();
        }
        if session.is_empty()
            || session.contains('/')
            || session.contains('\\')
            || session.contains("..")
        {
            return None;
        }
        let descriptor = self.sessions_dir.join(format!("{session}.json"));
        let resolved = std::fs::read(&descriptor)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|doc| {
                doc.get("memory")?
                    .get("mcp_path")?
                    .as_str()
                    .and_then(retained_mcp_path)
                    .map(str::to_owned)
            });
        if descriptor.exists() {
            self.session_mcp_paths
                .lock()
                .insert(session.to_owned(), resolved.clone());
        }
        resolved
    }

    #[cfg(test)]
    pub fn attach(self: &Arc<Self>, events: mpsc::UnboundedSender<MachineEvent>) -> Uplink {
        self.attach_with_protocol(events, crate::machine_protocol::MACHINE_PROTOCOL_VERSION)
    }

    pub fn attach_with_protocol(
        self: &Arc<Self>,
        events: mpsc::UnboundedSender<MachineEvent>,
        protocol: u16,
    ) -> Uplink {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        *self.uplink.lock() = Some(RelayLink {
            id,
            protocol,
            events,
        });
        self.pending.lock().clear();
        Uplink {
            relay: Arc::downgrade(self),
            id,
        }
    }

    /// Complete one relayed request. Unknown or late replies are ignored.
    pub fn reply(&self, request_id: &str, response: Response) {
        if let Some(waiter) = self.pending.lock().remove(request_id) {
            let _ = waiter.send(response);
        }
    }

    /// Evict cached discovery entries (e.g., on capability revocation, instance
    /// digest change, or active safety fence).
    pub fn invalidate_discovery(&self) {
        self.discovery.lock().invalidate_all();
    }

    /// One MCP request: discovery survives an unavailable backend.
    /// Returns `(response, discovery_source)` where `discovery_source` is
    /// `"live"` or `"cached_outage_fallback"`.
    async fn forward_mcp_agent(
        &self,
        key: SessionAgentKey,
        mut request: Request,
    ) -> (Response, &'static str) {
        if request.path == "/mcp/blitz" {
            return (
                Response {
                    status: 410,
                    body: "retired_matrix_surface".to_owned(),
                },
                "live",
            );
        }
        if request.path == "/mcp/direct" {
            request.path = "/mcp".to_owned();
        }
        let path = request.path.clone();
        let message: Value = serde_json::from_str(&request.body).unwrap_or_default();
        let response = self.forward_agent(key, request).await;
        if response.status == 200 {
            let mut discovery = self.discovery.lock();
            if discovery.learn(&path, &message, &response.body)
                && let Ok(bytes) = serde_json::to_vec(&*discovery)
            {
                drop(discovery);
                let path = self.discovery_path.clone();
                // A cache: losing a write costs only a later outage's answer.
                tokio::task::spawn_blocking(move || {
                    let _ = std::fs::write(path, bytes);
                });
            }
            return (response, "live");
        }
        if response.status == UNAVAILABLE
            && let Some(answer) = self.discovery.lock().answer(&path, &message)
        {
            return (answer, "cached_outage_fallback");
        }
        (response, "live")
    }

    /// One MCP request: discovery survives an unavailable backend.
    #[cfg(test)]
    async fn forward_mcp(&self, session_id: String, request: Request) -> Response {
        self.forward_mcp_with_source(session_id, request).await.0
    }

    #[cfg(test)]
    async fn forward_mcp_with_source(
        &self,
        session_id: String,
        request: Request,
    ) -> (Response, &'static str) {
        self.forward_mcp_agent(SessionAgentKey::new(session_id, 1), request)
            .await
    }

    #[cfg(test)]
    async fn forward(&self, session_id: String, request: Request) -> Response {
        self.forward_agent(SessionAgentKey::new(session_id, 1), request)
            .await
    }

    async fn forward_agent(&self, key: SessionAgentKey, request: Request) -> Response {
        let Ok(_permit) = self.capacity.try_acquire() else {
            return Response::unavailable();
        };
        let deadline = if request.is_mcp_path() {
            TOOL_DEADLINE
        } else {
            TURN_DEADLINE
        };
        let request_id = format!(
            "memory-{}-{}",
            self.instance,
            self.next.fetch_add(1, Ordering::Relaxed)
        );
        let (sender, receiver) = oneshot::channel();
        {
            let uplink = self.uplink.lock();
            let Some(link) = uplink.as_ref() else {
                return Response::unavailable();
            };
            if key.agent_no() != 1
                && link.protocol < crate::machine_protocol::SESSION_AGENTS_PROTOCOL_VERSION
            {
                return Response {
                    status: 403,
                    body: "session agent protocol required".into(),
                };
            }
            self.pending.lock().insert(request_id.clone(), sender);
            if link
                .events
                .send(MachineEvent::MemoryRelayRequest {
                    request_id: request_id.clone(),
                    session_id: key.session_id().to_owned(),
                    agent_no: (key.agent_no() != 1).then_some(key.agent_no()),
                    request,
                })
                .is_err()
            {
                self.pending.lock().remove(&request_id);
                return Response::unavailable();
            }
        }
        let result = tokio::time::timeout(deadline, receiver).await;
        self.pending.lock().remove(&request_id);
        match result {
            Ok(Ok(response)) => response,
            _ => Response::unavailable(),
        }
    }
}

// Historical session descriptors may outlive their Provider generation.
fn retained_mcp_path(path: &str) -> Option<&'static str> {
    match path {
        "/mcp" | "/mcp/direct" => Some("/mcp"),
        "/mcp/blitz" => Some("/mcp/blitz"),
        _ => None,
    }
}

async fn serve(
    State(relay): State<Arc<MemoryRelay>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> HttpResponse {
    let session = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .and_then(|token| relay.authenticate_agent(token));
    let Some(key) = session else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    // MCP clients probe GET for a server stream; the backend has none.
    if method != Method::POST {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Ok(text) = String::from_utf8(body.to_vec()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let raw_path = uri.path();
    // Retained native clients may still be mounted at the old private direct
    // URL. Both spellings consult the session binding (including a retired
    // Blitz binding, which is refused) and only /mcp leaves this Machine.
    let effective_path = if matches!(raw_path, "/mcp" | "/mcp/direct") {
        relay
            .bound_mcp_path(key.session_id())
            .unwrap_or_else(|| "/mcp".to_owned())
    } else {
        raw_path.to_owned()
    };
    if effective_path == "/mcp/blitz" {
        return (StatusCode::GONE, "retired_matrix_surface").into_response();
    }
    let request = Request {
        path: effective_path,
        body: text,
        headers: MCP_HEADERS
            .iter()
            .filter_map(|name| {
                let value = headers.get(*name)?.to_str().ok()?;
                Some(((*name).to_owned(), value.to_owned()))
            })
            .collect(),
    };
    if request.validate().is_err() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (response, discovery_source) = if request.is_mcp_path() {
        relay.forward_mcp_agent(key, request).await
    } else {
        (relay.forward_agent(key, request).await, "live")
    };
    (
        StatusCode::from_u16(response.status).unwrap_or(StatusCode::SERVICE_UNAVAILABLE),
        [
            (header::CONTENT_TYPE, "application/json"),
            (
                header::HeaderName::from_static("x-cowboy-discovery-source"),
                discovery_source,
            ),
        ],
        response.body,
    )
        .into_response()
}

// ---- Home Machine ----------------------------------------------------------

#[derive(Deserialize)]
struct HomeBinding {
    schema: u16,
    provider: String,
    endpoint: String,
    token: String,
    #[serde(default)]
    projects: Vec<ProjectMapping>,
}

#[derive(Deserialize)]
struct ProjectMapping {
    workspace: Option<String>,
    machine: Option<String>,
    project: String,
}

/// The backend identity of a Cowboy Provider. Each has its own credential.
fn client_name(provider: &str) -> &str {
    match provider {
        "claude-code" => "claude",
        other => other,
    }
}

fn config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
}

fn read_private(path: &Path) -> Result<Option<Vec<u8>>> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        metadata.is_file()
            && metadata.mode() & 0o077 == 0
            && metadata.uid() == rustix::process::geteuid().as_raw()
            && metadata.len() <= 65_536,
        "memory binding must be a private regular file"
    );
    Ok(Some(std::fs::read(path)?))
}

fn home_binding(config: &Path, provider: &str) -> Result<HomeBinding> {
    let name = client_name(provider);
    ensure!(
        !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
        "invalid memory client"
    );
    let path = config.join(format!("cowboy/memory/zion/{name}.json"));
    let bytes = read_private(&path)?.with_context(|| format!("no memory binding for {name}"))?;
    let binding: HomeBinding = serde_json::from_slice(&bytes).context("parsing memory binding")?;
    ensure!(
        binding.schema == 1 && binding.provider == name,
        "memory binding belongs to another client"
    );
    ensure!(
        permitted_endpoint(&binding.endpoint),
        "memory endpoint would expose its credential"
    );
    Ok(binding)
}

/// HTTPS, or plain HTTP on this host only: the same rule as Provider clients.
fn permitted_endpoint(endpoint: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(endpoint) else {
        return false;
    };
    url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.path() == "/"
        && (url.scheme() == "https"
            || url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "[::1]")))
}

/// One logical project for a workspace on any Machine: an exact mapping wins,
/// then the workspace's mapping elsewhere, then the workspace id. The backend
/// still checks the project against this client's grant.
fn project_for(binding: &HomeBinding, identity: &Identity) -> Result<String> {
    let workspace = identity
        .workspace
        .as_deref()
        .context("session has no workspace")?;
    let mapped: Vec<_> = binding
        .projects
        .iter()
        .filter(|entry| entry.workspace.as_deref() == Some(workspace))
        .collect();
    if let Some(entry) = mapped
        .iter()
        .find(|entry| entry.machine.as_deref() == Some(identity.machine.as_str()))
    {
        return Ok(entry.project.clone());
    }
    Ok(match mapped.as_slice() {
        [first, rest @ ..] if rest.iter().all(|entry| entry.project == first.project) => {
            first.project.clone()
        }
        _ => workspace.to_owned(),
    })
}

fn backend_binding(identity: &Identity, project: String) -> Value {
    json!({
        "project": project,
        "machine": identity.machine,
        "session": identity.session,
    })
}

/// `/v1` bodies carry the binding in JSON; the client's claim is replaced.
fn bind_body(request: &Request, binding: &Value) -> Result<String> {
    if request.is_mcp_path() {
        return Ok(request.body.clone());
    }
    let mut body: Value = serde_json::from_str(&request.body).context("parsing memory request")?;
    body.as_object_mut()
        .context("memory request is not an object")?
        .insert("binding".to_owned(), binding.clone());
    Ok(serde_json::to_string(&body)?)
}

async fn home_request(identity: &Identity, request: &Request) -> Result<Response> {
    request.validate()?;
    if request.path == "/mcp/blitz" {
        return Ok(Response {
            status: 410,
            body: "retired_matrix_surface".to_owned(),
        });
    }
    // Home Machine fail-closed surface verification (H6): if Controller pinned
    // an experiment surface_id on Identity, enforce exact path match before forwarding.
    if request.is_mcp_path()
        && let Some(surface_id) = identity.surface_id.as_deref()
        && !matches!(surface_id, "legacy_hybrid" | "direct_v1" | "direct_v2")
    {
        return Ok(Response {
            status: 403,
            body: "invalid Matrix surface binding".to_owned(),
        });
    }
    let config = config_home().context("no configuration directory")?;
    let binding = home_binding(&config, &identity.provider)?;
    let mut response = backend_request(identity, request, &binding)?.send().await?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= MAX_BODY_BYTES,
            "memory response exceeds its limit"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(Response {
        status,
        body: String::from_utf8(bytes).context("memory response is not text")?,
    })
}

fn backend_request(
    identity: &Identity,
    request: &Request,
    binding: &HomeBinding,
) -> Result<reqwest::RequestBuilder> {
    let selected = backend_binding(identity, project_for(binding, identity)?);
    let body = bind_body(request, &selected)?;
    let url = format!(
        "{}{}",
        binding.endpoint.trim_end_matches('/'),
        if request.path == "/mcp/direct" {
            "/mcp"
        } else {
            &request.path
        }
    );
    let deadline = if request.is_mcp_path() {
        TOOL_DEADLINE
    } else {
        TURN_DEADLINE
    };
    let client = HOME_CLIENT
        .as_ref()
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    // Only the home Machine sets Zion's authoritative binding header.
    let selected = selected.to_string();
    let mut outgoing = client
        .post(url)
        .timeout(deadline)
        .bearer_auth(&binding.token)
        .header(header::CONTENT_TYPE, "application/json")
        .header("X-Zion-Binding", &selected);
    for (name, value) in &request.headers {
        outgoing = outgoing.header(name, value);
    }
    Ok(outgoing.body(body))
}

// The backend listens on this host: never send it through a proxy.
static HOME_CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| {
    // Building a client without a provider panics; this is idempotent.
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(HOME_CONNECT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())
});
static HOME_CAPACITY: Semaphore = Semaphore::const_new(MAX_IN_FLIGHT);

/// Serve one relayed request on the home Machine and answer on `events`.
pub fn serve_home(
    request_id: String,
    identity: Identity,
    request: Request,
    events: mpsc::UnboundedSender<MachineEvent>,
) {
    tokio::spawn(async move {
        let response = match HOME_CAPACITY.try_acquire() {
            Err(_) => Response::unavailable(),
            Ok(_permit) => home_request(&identity, &request)
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!(error = %format!("{error:#}"), "memory relay request failed");
                    Response::unavailable()
                }),
        };
        let _ = events.send(MachineEvent::MemoryRelayResponse {
            request_id,
            response,
        });
    });
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn identity(workspace: Option<&str>, machine: &str) -> Identity {
        Identity {
            provider: "grok".to_owned(),
            session: "sess-1".to_owned(),
            machine: machine.to_owned(),
            workspace: workspace.map(str::to_owned),
            surface_id: None,
        }
    }

    fn binding(projects: Value) -> HomeBinding {
        serde_json::from_value(json!({
            "schema":1,"provider":"grok","endpoint":"http://127.0.0.1:1","token":"t","projects":projects,
        }))
        .unwrap()
    }

    #[test]
    fn a_workspace_is_one_project_on_every_machine() {
        let mapped = binding(json!([
            {"workspace":"cow","machine":"hawk","project":"cowboy"},
            {"workspace":"cow","machine":"falcon","project":"cowboy"},
            {"workspace":"split","machine":"hawk","project":"a"},
            {"workspace":"split","machine":"falcon","project":"b"},
        ]));
        let project = |workspace, machine| project_for(&mapped, &identity(workspace, machine));
        assert_eq!(project(Some("cow"), "hawk").unwrap(), "cowboy");
        assert_eq!(project(Some("cow"), "ovh").unwrap(), "cowboy");
        assert_eq!(project(Some("split"), "falcon").unwrap(), "b");
        // An ambiguous or unknown workspace is left for the grant check.
        assert_eq!(project(Some("split"), "ovh").unwrap(), "split");
        assert_eq!(project(Some("new"), "ovh").unwrap(), "new");
        assert!(project(None, "ovh").is_err());
    }

    #[test]
    fn a_client_cannot_claim_another_binding() {
        let selected = backend_binding(&identity(Some("w"), "hawk"), "p".to_owned());
        let claimed = Request {
            path: "/v1/context".to_owned(),
            body: r#"{"binding":{"project":"secret","machine":"x","session":"y"},"payload":1}"#
                .to_owned(),
            headers: Vec::new(),
        };
        let bound: Value = serde_json::from_str(&bind_body(&claimed, &selected).unwrap()).unwrap();
        assert_eq!(bound["binding"]["project"], "p");
        assert_eq!(bound["binding"]["session"], "sess-1");
        assert_eq!(bound["payload"], 1);
    }

    #[test]
    fn memory_backend_requests_set_only_zion_binding_from_the_authoritative_identity() {
        let home = binding(json!([{"workspace":"w","machine":"hawk","project":"p"}]));
        let session = identity(Some("w"), "hawk");
        for path in ["/v1/context", "/mcp"] {
            let claimed = Request {
                path: path.to_owned(),
                body: r#"{"binding":{"project":"other"},"payload":1}"#.to_owned(),
                headers: Vec::new(),
            };
            let outgoing = backend_request(&session, &claimed, &home)
                .unwrap()
                .build()
                .unwrap();
            let headers = outgoing.headers();
            let selected = backend_binding(&session, "p".to_owned()).to_string();
            assert_eq!(headers["x-zion-binding"], selected);
            assert!(!headers.contains_key("x-matrix-binding"));
            let body: Value =
                serde_json::from_slice(outgoing.body().unwrap().as_bytes().unwrap()).unwrap();
            if path == "/v1/context" {
                assert_eq!(
                    body["binding"],
                    serde_json::from_str::<Value>(&selected).unwrap()
                );
            } else {
                // An MCP message is unchanged; only the header supplies its binding.
                assert_eq!(body["binding"]["project"], "other");
            }
        }
    }

    #[test]
    fn memory_home_binding_reads_only_zion() {
        let root = tempfile::tempdir().unwrap();
        let write = |directory: &str, endpoint: &str| {
            let directory = root.path().join(directory);
            std::fs::create_dir_all(&directory).unwrap();
            let path = directory.join("codex.json");
            std::fs::write(
                &path,
                json!({"schema":1,"provider":"codex","endpoint":endpoint,"token":"t"}).to_string(),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            path
        };
        write("matrix", "https://legacy.example");
        write("cowboy/memory/matrix", "https://matrix.example");
        let resolve = || home_binding(root.path(), "codex");
        assert!(resolve().is_err());
        let zion = write("cowboy/memory/zion", "https://zion.example");
        assert_eq!(resolve().unwrap().endpoint, "https://zion.example");
        // A bad canonical file disables memory.
        std::fs::set_permissions(&zion, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(resolve().is_err());
        std::fs::remove_file(zion).unwrap();
        assert!(resolve().is_err());
        // Other Providers, including isolated variants, never inherit Codex's binding.
        for provider in ["claude-code", "codex-deepseek", "claude-deepseek"] {
            assert!(home_binding(root.path(), provider).is_err());
        }
    }

    #[test]
    fn claude_code_uses_its_backend_client_and_bindings_stay_private() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("cowboy/memory/zion");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("claude.json");
        let binding = |provider: &str, endpoint: &str| {
            json!({"schema":1,"provider":provider,"endpoint":endpoint,"token":"t"}).to_string()
        };
        std::fs::write(&path, binding("claude", "http://127.0.0.1:1")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(home_binding(root.path(), "claude-code").is_ok());
        // A copied credential or a plaintext remote endpoint is refused.
        for (provider, endpoint) in [
            ("codex", "http://127.0.0.1:1"),
            ("claude", "http://zion.example:7331"),
        ] {
            std::fs::write(&path, binding(provider, endpoint)).unwrap();
            assert!(home_binding(root.path(), "claude-code").is_err());
        }
        std::fs::write(&path, binding("claude", "https://zion.example")).unwrap();
        assert!(home_binding(root.path(), "claude-code").is_ok());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(home_binding(root.path(), "claude-code").is_err());
        assert!(home_binding(root.path(), "../claude").is_err());
        assert!(home_binding(root.path(), "grok").is_err());
    }

    #[tokio::test]
    async fn symlinked_state_root_binds_memory_relay_to_real_outbox() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("cowboy-machine");
        let alias = tmp.path().join("matrix-machine");
        std::fs::create_dir(&state).unwrap();
        std::os::unix::fs::symlink("cowboy-machine", &alias).unwrap();
        let relay = MemoryRelay::start(&alias).await.unwrap();
        std::fs::remove_file(&alias).unwrap();
        let outbox = state
            .canonicalize()
            .unwrap()
            .join("extensions/memory-outbox");
        assert_eq!(
            relay.session_access("fixture")["state_dir"],
            json!(outbox.join("fixture"))
        );
        assert_eq!(
            relay.agent_access(&SessionAgentKey::new("fixture", 2))["state_dir"],
            json!(outbox.join("session-agents/fixture/2"))
        );
    }

    #[tokio::test]
    async fn relay_token_retains_the_producing_agent_after_switch() {
        let root = tempfile::tempdir().unwrap();
        let relay = MemoryRelay::start(root.path()).await.unwrap();
        let first = SessionAgentKey::new("fixture", 1);
        let second = SessionAgentKey::new("fixture", 2);
        assert_eq!(
            relay.authenticate_agent(&relay.agent_token(&first)),
            Some(first)
        );
        assert_eq!(
            relay.authenticate_agent(&relay.agent_token(&second)),
            Some(second)
        );
    }

    #[tokio::test]
    async fn tokens_name_their_session_and_survive_a_restart() {
        let root = tempfile::tempdir().unwrap();
        let first = MemoryRelay::start(root.path()).await.unwrap();
        let access = first.session_access("sess-a.b");
        let token = access["token"].as_str().unwrap();
        assert_eq!(first.authenticate(token).unwrap(), "sess-a.b");
        assert!(first.authenticate("cbm1.sess-a.b.00").is_none());
        assert!(
            first
                .authenticate(&token.replace("sess-a", "sess-c"))
                .is_none()
        );
        // The first listener still holds the port: the record and tokens survive.
        let second = MemoryRelay::start(root.path()).await.unwrap();
        assert_eq!(second.authenticate(token).unwrap(), "sess-a.b");
    }

    #[test]
    fn discovery_outlives_the_backend_and_nothing_else_does() {
        let initialize =
            json!({"id": 7, "method": "initialize", "params": {"protocolVersion": "v1"}});
        let list = json!({"id": 8, "method": "tools/list"});
        let mut discovery = McpDiscovery::default();
        // Nothing learned yet: the client sees the outage.
        assert!(discovery.answer("/mcp", &list).is_none());
        assert!(discovery.learn(
            "/mcp",
            &list,
            r#"{"id":1,"result":{"tools":[{"name":"memory_search"}]}}"#
        ));
        assert!(!discovery.learn(
            "/mcp",
            &list,
            r#"{"id":2,"result":{"tools":[{"name":"memory_search"}]}}"#
        ));
        assert!(!discovery.learn("/mcp", &list, r#"{"id":3,"error":{"code":1}}"#));
        assert!(discovery.learn(
            "/mcp",
            &initialize,
            r#"{"result":{"protocolVersion":"v1"}}"#
        ));

        let answer = discovery.answer("/mcp", &list).unwrap();
        assert_eq!(answer.status, 200);
        let answer: Value = serde_json::from_str(&answer.body).unwrap();
        assert_eq!(answer["id"], 8);
        assert_eq!(answer["result"]["tools"][0]["name"], "memory_search");
        // Another protocol version was never negotiated.
        let other = json!({"id": 9, "method": "initialize", "params": {"protocolVersion": "v2"}});
        assert!(discovery.answer("/mcp", &other).is_none());
        // Startup continues; a real call still reports the outage.
        let notification = json!({"method": "notifications/initialized"});
        assert_eq!(discovery.answer("/mcp", &notification).unwrap().status, 202);
        let probe = json!({"id": 1, "method": "server/discover"});
        assert_eq!(discovery.answer("/mcp", &probe).unwrap().status, 400);
        let call = json!({"id": 2, "method": "tools/call", "params": {"name": "memory_search"}});
        assert!(discovery.answer("/mcp", &call).is_none());
        assert!(!discovery.learn("/mcp", &call, r#"{"result":{"content":"private"}}"#));
    }

    #[tokio::test]
    async fn a_session_started_during_an_outage_still_gets_its_tools() {
        let root = tempfile::tempdir().unwrap();
        let relay = MemoryRelay::start(root.path()).await.unwrap();
        relay.discovery.lock().learn(
            "/mcp",
            &json!({"method": "tools/list"}),
            r#"{"result":{"tools":[]}}"#,
        );
        let request = Request {
            path: "/mcp".to_owned(),
            body: r#"{"id":3,"method":"tools/list"}"#.to_owned(),
            headers: Vec::new(),
        };
        // Never attached: the backend is unreachable.
        let response = relay.forward_mcp("s".to_owned(), request).await;
        assert_eq!(response.status, 200);
        assert!(response.body.contains("tools"));
    }

    #[tokio::test]
    async fn a_lost_uplink_answers_at_once() {
        let root = tempfile::tempdir().unwrap();
        let relay = MemoryRelay::start(root.path()).await.unwrap();
        let request = Request {
            path: "/v1/context".to_owned(),
            body: "{}".to_owned(),
            headers: Vec::new(),
        };
        // Never attached.
        let response = relay.forward("s".to_owned(), request.clone()).await;
        assert_eq!(response.status, 503);
        // Attached, then dropped while waiting.
        let (sender, mut events) = mpsc::unbounded_channel();
        let uplink = relay.attach(sender);
        let waiting = tokio::spawn({
            let relay = Arc::clone(&relay);
            async move { relay.forward("s".to_owned(), request).await }
        });
        assert!(events.recv().await.is_some());
        drop(uplink);
        assert_eq!(waiting.await.unwrap().status, 503);
    }

    #[tokio::test]
    async fn a_reply_reaches_its_waiter_over_http() {
        let root = tempfile::tempdir().unwrap();
        let relay = MemoryRelay::start(root.path()).await.unwrap();
        let (sender, mut events) = mpsc::unbounded_channel();
        let _uplink = relay.attach(sender);
        let answering = Arc::clone(&relay);
        tokio::spawn(async move {
            let Some(MachineEvent::MemoryRelayRequest {
                request_id,
                session_id,
                request,
                ..
            }) = events.recv().await
            else {
                panic!("expected a relay request");
            };
            assert_eq!((session_id.as_str(), request.path.as_str()), ("s1", "/mcp"));
            assert_eq!(
                request.headers,
                [("mcp-method".to_owned(), "tools/list".to_owned())]
            );
            answering.reply(
                &request_id,
                Response {
                    status: 200,
                    body: r#"{"ok":true}"#.to_owned(),
                },
            );
        });
        let access = relay.session_access("s1");
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = format!("{}/mcp", access["endpoint"].as_str().unwrap());
        let refused = client.post(&url).body("{}").send().await.unwrap();
        assert_eq!(refused.status(), 401);
        let answered = client
            .post(&url)
            .bearer_auth(access["token"].as_str().unwrap())
            .header("Mcp-Method", "tools/list")
            .header("X-Other", "dropped")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(answered.status(), 200);
        assert_eq!(answered.text().await.unwrap(), r#"{"ok":true}"#);
    }

    #[tokio::test]
    async fn retired_blitz_path_is_refused_even_with_cached_discovery() {
        let root = tempfile::tempdir().unwrap();
        let relay = MemoryRelay::start(root.path()).await.unwrap();
        relay.discovery.lock().learn(
            "/mcp",
            &json!({"method": "tools/list"}),
            r#"{"result":{"tools":[{"name":"memory_search"}]}}"#,
        );
        assert!(!relay.discovery.lock().learn(
            "/mcp/blitz",
            &json!({"method": "tools/list"}),
            r#"{"result":{"tools":[{"name":"status"},{"name":"read"}]}}"#,
        ));
        let blitz_req = Request {
            path: "/mcp/blitz".to_owned(),
            body: r#"{"id":7,"method":"tools/list"}"#.to_owned(),
            headers: Vec::new(),
        };
        blitz_req.validate().unwrap();
        let blitz_resp = relay.forward_mcp("s".to_owned(), blitz_req).await;
        assert_eq!(blitz_resp.status, 410);
        assert!(blitz_resp.body.contains("retired_matrix_surface"));
        assert!(!blitz_resp.body.contains("memory_search"));

        // Direct HTTP POST /mcp/blitz and home_request also return HTTP 410 Gone.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let http_resp = client
            .post(format!("{}/mcp/blitz", relay.endpoint))
            .bearer_auth(relay.token("s"))
            .body(r#"{"id":8,"method":"tools/list"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(http_resp.status(), 410);
        assert_eq!(http_resp.text().await.unwrap(), "retired_matrix_surface");

        let home_resp = home_request(
            &Identity {
                provider: "codex".to_owned(),
                session: "s".to_owned(),
                machine: "hawk".to_owned(),
                workspace: None,
                surface_id: None,
            },
            &Request {
                path: "/mcp/blitz".to_owned(),
                body: "{}".to_owned(),
                headers: Vec::new(),
            },
        )
        .await
        .unwrap();
        assert_eq!(home_resp.status, 410);
        assert!(home_resp.body.contains("retired_matrix_surface"));
    }

    #[tokio::test]
    async fn direct_mcp_surface_and_same_path_scoped_discovery_cache_are_isolated() {
        let root = tempfile::tempdir().unwrap();
        let relay = MemoryRelay::start(root.path()).await.unwrap();
        relay.discovery.lock().learn(
            "/mcp",
            &json!({"method": "tools/list"}),
            r#"{"result":{"tools":[{"name":"memory_search"},{"name":"memory_get"}]}}"#,
        );
        assert!(!relay.discovery.lock().learn(
            "/mcp/direct",
            &json!({"method": "tools/list"}),
            r#"{"result":{"tools":[{"name":"memory_search"},{"name":"memory_get"}]}}"#,
        ));
        let direct_req = Request {
            path: "/mcp/direct".to_owned(),
            body: r#"{"id":11,"method":"tools/list"}"#.to_owned(),
            headers: Vec::new(),
        };
        direct_req.validate().unwrap();
        let (resp, source) = relay
            .forward_mcp_with_source("s-direct".to_owned(), direct_req)
            .await;
        assert_eq!(resp.status, 200);
        assert_eq!(source, "cached_outage_fallback");
        assert!(resp.body.contains("memory_get"));
        assert!(!resp.body.contains("memory_read"));

        // Same path `/mcp` with two different serving digests/instances never collides!
        let scope_v1 = DiscoveryScope {
            home_instance_id: "inst-a".to_owned(),
            serving_version_digest: "sha256:aaa".to_owned(),
            surface_id: "direct_v2".to_owned(),
            capability_scope_digest: "sha256:cap1".to_owned(),
        };
        let scope_v2 = DiscoveryScope {
            home_instance_id: "inst-a".to_owned(),
            serving_version_digest: "sha256:bbb".to_owned(),
            surface_id: "direct_v2".to_owned(),
            capability_scope_digest: "sha256:cap1".to_owned(),
        };
        let req_msg = json!({"id": 12, "method": "tools/list"});
        {
            let mut disc = relay.discovery.lock();
            assert!(disc.learn_scoped(
                "/mcp",
                &scope_v1,
                &req_msg,
                r#"{"result":{"tools":[{"name":"t_v1"}]}}"#
            ));
            assert!(disc.learn_scoped(
                "/mcp",
                &scope_v2,
                &req_msg,
                r#"{"result":{"tools":[{"name":"t_v2"}]}}"#
            ));
            let a1 = disc.answer_scoped("/mcp", &scope_v1, &req_msg).unwrap();
            let a2 = disc.answer_scoped("/mcp", &scope_v2, &req_msg).unwrap();
            assert!(a1.body.contains("t_v1") && !a1.body.contains("t_v2"));
            assert!(a2.body.contains("t_v2") && !a2.body.contains("t_v1"));
        }
        relay.invalidate_discovery();
        assert!(
            relay
                .discovery
                .lock()
                .answer_scoped("/mcp", &scope_v1, &req_msg)
                .is_none()
        );
    }

    #[test]
    fn retained_direct_mcp_url_survives_machine_restart() {
        let root = tempfile::tempdir().unwrap();
        let runtime = || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
        };
        let before = runtime();
        let (endpoint, token) = before.block_on(async {
            let relay = MemoryRelay::start(root.path()).await.unwrap();
            relay.register_session_mcp_path("sess-mem", Some("/mcp/direct"));
            assert_eq!(relay.bound_mcp_path("sess-mem").as_deref(), Some("/mcp"));
            (relay.endpoint.clone(), relay.token("sess-mem"))
        });
        // Dropping the runtime closes the old listener. The retained native
        // bridge still has the old endpoint, token and /mcp/direct URL.
        drop(before);
        let sessions_dir = root.path().join("extensions/sessions");
        std::fs::create_dir_all(&sessions_dir).unwrap();
        for (session, path) in [("sess-mem", "/mcp/direct"), ("sess-blitz", "/mcp/blitz")] {
            std::fs::write(
                sessions_dir.join(format!("{session}.json")),
                json!({"schema":1,"memory":{"protocol":"zion_http_v1","mcp_path":path}})
                    .to_string(),
            )
            .unwrap();
        }

        runtime().block_on(async {
            let relay = MemoryRelay::start(root.path()).await.unwrap();
            assert_eq!(relay.endpoint, endpoint);
            assert_eq!(relay.token("sess-mem"), token);
            assert!(relay.session_mcp_paths.lock().is_empty());
            let (tx, mut rx) = mpsc::unbounded_channel();
            let _uplink = relay.attach(tx);
            let _ = rustls::crypto::ring::default_provider().install_default();
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let relay_reply = Arc::clone(&relay);
            let responder = tokio::spawn(async move {
                for _ in 0..2 {
                    let Some(MachineEvent::MemoryRelayRequest {
                        request_id, session_id, request, ..
                    }) = rx.recv().await else { panic!("expected relay request") };
                    assert_eq!(session_id, "sess-mem");
                    assert_eq!(request.path, "/mcp");
                    relay_reply.reply(
                        &request_id,
                        Response {
                            status: 200,
                            body: r#"{"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"memory_search"}]}}"#.to_owned(),
                        },
                    );
                }
            });
            for path in ["/mcp/direct", "/mcp"] {
                let response = client
                    .post(format!("{endpoint}{path}"))
                    .bearer_auth(&token)
                    .body(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.status(), 200);
                assert!(response.text().await.unwrap().contains("memory_search"));
            }
            assert_eq!(relay.bound_mcp_path("sess-mem").as_deref(), Some("/mcp"));
            // The private compatibility alias cannot bypass authentication or
            // a retained retired-surface binding.
            for (bearer, status) in [("invalid".to_owned(), 401), (relay.token("sess-blitz"), 410)] {
                let response = client
                    .post(format!("{endpoint}/mcp/direct"))
                    .bearer_auth(bearer)
                    .body("{}")
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.status(), status);
            }
            responder.await.unwrap();
        });
    }

    #[tokio::test]
    async fn admission_403_denials_never_fall_back_to_cached_discovery() {
        let root = tempfile::tempdir().unwrap();
        let relay = MemoryRelay::start(root.path()).await.unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let _uplink = relay.attach(tx);

        let relay_reply = Arc::clone(&relay);
        let responder = tokio::spawn(async move {
            let replies = [
                Response {
                    status: 200,
                    body:
                        r#"{"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"memory_search"}]}}"#
                            .to_owned(),
                },
                Response {
                    status: 403,
                    body: r#"{"error":"invalid_experiment_surface_target"}"#.to_owned(),
                },
                Response::unavailable(),
            ];
            for reply in replies {
                if let Some(MachineEvent::MemoryRelayRequest { request_id, .. }) = rx.recv().await {
                    relay_reply.reply(&request_id, reply);
                }
            }
        });

        let req = Request {
            path: "/mcp/direct".to_owned(),
            body: r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#.to_owned(),
            headers: Vec::new(),
        };

        let (ok_resp, ok_src) = relay
            .forward_mcp_with_source("sess-1".to_owned(), req.clone())
            .await;
        assert_eq!(ok_resp.status, 200);
        assert_eq!(ok_src, "live");

        let (denied_resp, denied_src) = relay
            .forward_mcp_with_source("sess-1".to_owned(), req.clone())
            .await;
        assert_eq!(denied_resp.status, 403);
        assert_eq!(denied_src, "live");
        assert!(
            denied_resp
                .body
                .contains("invalid_experiment_surface_target")
        );

        let (outage_resp, outage_src) = relay
            .forward_mcp_with_source("sess-1".to_owned(), req)
            .await;
        assert_eq!(outage_resp.status, 200);
        assert_eq!(outage_src, "cached_outage_fallback");
        assert!(outage_resp.body.contains("memory_search"));

        responder.await.unwrap();
    }
}
