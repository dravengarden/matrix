//! The memory backend on this host. Each Provider has its own private binding
//! with the credential and the projects, in the format of a home Machine.
//! The identity comes from the ledger. Memory is optional, so every fault here
//! is an answer, and nothing is asked twice or kept for later.
use anyhow::{Context, Result, ensure};
use aside::Mutex;
use machine_wire::{MemoryIdentity, MemoryRequest, MemoryResponse};
use reqwest::header::{CONTENT_TYPE, HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::Semaphore;

const CONNECT: Duration = Duration::from_secs(2);
/// A `/v1` question is part of a turn. The worker itself waits five seconds.
const TURN: Duration = Duration::from_secs(8);
const TOOL: Duration = Duration::from_secs(30);
const LIMIT: usize = 1_048_576;
const PLACES: usize = 32;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::host) struct Backend {
    /// The private binding file of each Provider.
    bindings: BTreeMap<String, PathBuf>,
    /// The name under which the backend knows a Machine. One host stays one
    /// machine in memory, whichever service runs the session. A Machine
    /// without a name gets no memory.
    machines: BTreeMap<String, String>,
}

impl Backend {
    pub(in crate::host) fn fits(&self, machines: &BTreeMap<String, String>) -> bool {
        !self.bindings.is_empty()
            && self.bindings.iter().all(|(provider, file)| {
                matches!(provider.as_str(), "codex" | "antigravity" | "claude-code")
                    && file.is_absolute()
            })
            && self
                .machines
                .iter()
                .all(|(id, name)| machines.contains_key(id) && named(name))
    }
}

/// An identity as the backend accepts it.
fn named(text: &str) -> bool {
    (1..=160).contains(&text.len())
        && text.as_bytes()[0].is_ascii_alphanumeric()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:@/-".contains(&b))
}

#[derive(Deserialize)]
struct Binding {
    schema: u16,
    provider: String,
    endpoint: String,
    token: String,
    #[serde(default)]
    projects: Vec<Mapping>,
}

#[derive(Deserialize)]
struct Mapping {
    #[serde(default)]
    workspace: String,
    #[serde(default)]
    machine: String,
    project: String,
}

impl Binding {
    /// The reason never contains text of the file.
    fn read(provider: &str, path: &Path) -> Result<Self> {
        let file = std::fs::File::open(path).context("the binding cannot be opened")?;
        let about = file.metadata()?;
        ensure!(
            about.is_file() && about.mode() & 0o037 == 0,
            "the binding is not a private regular file"
        );
        let mut bytes = Vec::new();
        file.take(65_537).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 65_536, "the binding is too large");
        let own: Self = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("the binding is not valid"))?;
        ensure!(
            own.schema == 1
                && own.provider == provider
                && !own.token.is_empty()
                && permitted(&own.endpoint),
            "the binding does not fit"
        );
        Ok(own)
    }

    /// The project of this exact row, else none. A name here may by chance be
    /// that of another project in the backend, so it is never passed on.
    fn project(&self, machine: &str, workspace: &str) -> Option<&str> {
        self.projects
            .iter()
            .find(|row| row.machine == machine && row.workspace == workspace)
            .map(|row| row.project.as_str())
    }
}

/// TLS, or this host alone. Anything else would show the credential.
fn permitted(endpoint: &str) -> bool {
    reqwest::Url::parse(endpoint).is_ok_and(|url| {
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/"
            && (url.scheme() == "https"
                || url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "[::1]")))
    })
}

pub(super) struct Client {
    http: Option<reqwest::Client>,
    bindings: BTreeMap<String, Binding>,
    machines: BTreeMap<String, String>,
    places: Semaphore,
    said: Mutex<BTreeMap<String, &'static str>>,
}

impl Client {
    /// A missing or wrong binding costs memory, never the start of the service.
    pub(super) fn open(cfg: &Backend) -> Self {
        let mut bindings = BTreeMap::new();
        for (provider, path) in &cfg.bindings {
            match Binding::read(provider, path) {
                Ok(binding) => {
                    bindings.insert(provider.clone(), binding);
                }
                Err(reason) => eprintln!("memory: {provider} is off: {reason}"),
            }
        }
        let http = net::client(Some(CONNECT))
            .no_proxy()
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .referer(false)
            .build()
            .inspect_err(|_| eprintln!("memory: no HTTP client"))
            .ok();
        Self {
            http,
            bindings,
            machines: cfg.machines.clone(),
            places: Semaphore::new(PLACES),
            said: Mutex::default(),
        }
    }

    pub(super) async fn ask(
        &self,
        identity: &MemoryIdentity,
        request: &MemoryRequest,
    ) -> MemoryResponse {
        let Ok(_place) = self.places.try_acquire() else {
            return MemoryResponse::unavailable();
        };
        let limit = if request.path == "/mcp" { TOOL } else { TURN };
        let answer = clock::timeout(limit, self.exchange(identity, request)).await;
        let answer = answer.unwrap_or(Err(Fault::Silent));
        let state = match &answer {
            Ok(got) if got.status < 400 => "answered",
            Ok(got) if got.status < 500 => "refused",
            Ok(_) => "failed",
            Err(Fault::Setup) => "not set up",
            Err(Fault::Silent) => "no answer",
        };
        self.say(identity, state);
        answer.unwrap_or_else(|_| MemoryResponse::unavailable())
    }

    /// One line for each change, with the kind of answer and never its text.
    fn say(&self, identity: &MemoryIdentity, state: &'static str) {
        let what = format!(
            "{} on {}, project {}",
            identity.provider,
            identity.machine,
            identity.workspace.as_deref().unwrap_or("none")
        );
        let mut said = self.said.lock().unwrap();
        if said.insert(what.clone(), state) != Some(state) {
            eprintln!("memory: {what}: {state}");
        }
    }

    async fn exchange(
        &self,
        identity: &MemoryIdentity,
        request: &MemoryRequest,
    ) -> Result<MemoryResponse, Fault> {
        let (own, machine) = self.known(identity).ok_or(Fault::Setup)?;
        let workspace = identity.workspace.as_deref().ok_or(Fault::Setup)?;
        // As the backend answers for a project without a grant: nothing is
        // broken, so nobody is told that memory is unavailable.
        let Some(project) = own.project(machine, workspace) else {
            return Ok(MemoryResponse {
                status: 403,
                body: r#"{"error":"project_not_mapped"}"#.into(),
            });
        };
        let outgoing = self
            .request(identity, request, own, machine, project)
            .ok_or(Fault::Setup)?;
        let mut reply = outgoing.send().await.map_err(|_| Fault::Silent)?;
        let status = reply.status().as_u16();
        let mut bytes = Vec::new();
        while let Some(chunk) = reply.chunk().await.map_err(|_| Fault::Silent)? {
            if bytes.len() + chunk.len() > LIMIT {
                return Err(Fault::Silent);
            }
            bytes.extend_from_slice(&chunk);
        }
        let body = String::from_utf8(bytes).map_err(|_| Fault::Silent)?;
        Ok(MemoryResponse { status, body })
    }

    fn known(&self, identity: &MemoryIdentity) -> Option<(&Binding, &str)> {
        let own = self.bindings.get(&identity.provider)?;
        Some((own, self.machines.get(&identity.machine)?))
    }

    fn request(
        &self,
        identity: &MemoryIdentity,
        request: &MemoryRequest,
        own: &Binding,
        machine: &str,
        project: &str,
    ) -> Option<reqwest::RequestBuilder> {
        let binding = json!({"project":project,"machine":machine,"session":identity.session});
        // The worker's own claim is replaced. An MCP message has only the header.
        let body = if request.path == "/mcp" {
            request.body.clone()
        } else {
            let mut body: Value = serde_json::from_str(&request.body).ok()?;
            body.as_object_mut()?
                .insert("binding".into(), binding.clone());
            body.to_string()
        };
        let url = format!("{}{}", own.endpoint.trim_end_matches('/'), request.path);
        let mut secret = HeaderValue::from_str(&format!("Bearer {}", own.token)).ok()?;
        secret.set_sensitive(true);
        let mut outgoing = self
            .http
            .as_ref()?
            .post(url)
            .header("authorization", secret)
            .header(CONTENT_TYPE, "application/json")
            .header("x-zion-binding", binding.to_string());
        for (name, value) in &request.headers {
            outgoing = outgoing.header(name, value);
        }
        Some(outgoing.body(body))
    }
}

enum Fault {
    Setup,
    Silent,
}

#[cfg(test)]
mod tests;
