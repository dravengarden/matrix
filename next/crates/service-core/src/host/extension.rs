//! Workspace extension management. Only the host selects publishers and release bytes.
//! Mutation requests name a displayed target. The Machine journals that exact operation.
pub mod agent;
mod catalog;
mod fetch;
mod history;
pub mod request;
use super::{
    Config,
    machine::{Machines, extensions::visible},
    now,
};
use crate::account_contract::ExtensionAction;
use crate::http::Caller;
use anyhow::ensure;
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode as Code, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
pub(super) use catalog::Pin;
pub(crate) use history::SCHEMA;
use ledger::Journal;
use machine_wire::{
    InstallLookup, InstallOutcome, InstallStep, InstallTarget, InstallTargetObservation,
    InstallTargetQuery, MachineCommand as Cmd, MachineEvent as Event, PluginInstallationState,
    PluginInventory, PluginKind,
    removal::{StepLookup, StepOutcome, UninstallStep},
};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use signin::SignIn;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::Duration,
};
type Result<T> = std::result::Result<T, Code>;
const UNKNOWN: Code = Code::SERVICE_UNAVAILABLE;
const STALE: Code = Code::CONFLICT;
const REPLY: Duration = Duration::from_secs(20);
/// The Machine downloads and unpacks the browser within the step's lease.
const BROWSER_INSTALL: Duration = Duration::from_secs(300);

fn hash(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}
fn digest<T: Serialize>(row: &T) -> Result<String> {
    serde_json::to_vec(row)
        .map(|v| hash(&v))
        .map_err(|_| UNKNOWN)
}
fn nonce() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| UNKNOWN)?;
    Ok(format!("ext-{:032x}", u128::from_be_bytes(bytes)))
}
pub(super) struct Manager {
    auth: SignIn,
    db: Journal,
    machines: Arc<Machines>,
    service: String,
    releases: Vec<catalog::Release>,
    /// Each with the person it was made for. Nobody else can use it.
    plans: Mutex<BTreeMap<String, (String, UninstallStep)>>,
}

/// Who asked for a change. It is checked again before the command leaves.
enum Approval {
    /// A person, by the subject, in a browser that signed in just now.
    Browser(String, HeaderMap),
    /// A session of that person, for a removal only. Its receipt opens with
    /// the claim.
    Session(Box<crate::join::control::plugins::Right>),
}

impl Approval {
    /// The exclusive end in Unix seconds.
    fn person(&self) -> Result<String> {
        match self {
            Self::Browser(person, _) => Ok(person.clone()),
            Self::Session(right) => right.person().ok_or(Code::FORBIDDEN),
        }
    }

    fn deadline(&self, auth: &SignIn) -> Result<u64> {
        match self {
            Self::Browser(_, headers) => auth.recent_browser(headers),
            Self::Session(right) => Ok(right.until_ms / 1000),
        }
    }

    fn claim(&self, db: &Journal, cmd: &Cmd) -> Result<()> {
        match self {
            Self::Browser(..) => history::claim(db, cmd).map(drop),
            Self::Session(right) => right
                .begin(|tx| history::claim_in(tx, cmd))
                .map_err(|_| STALE),
        }
    }

    fn dispatches(&self, auth: &SignIn) -> Result<()> {
        match self {
            Self::Browser(_, headers) => auth.recent_browser(headers).map(drop),
            Self::Session(right) if now() < right.until_ms => Ok(()),
            Self::Session(_) => Err(STALE),
        }
    }
}
pub(super) struct Catalog {
    releases: Vec<catalog::Release>,
    pub(super) reason: Option<&'static str>,
}

impl Catalog {
    pub(super) fn available(&self) -> bool {
        !self.releases.is_empty()
    }

    pub(super) fn prepare(cfg: &Config, db: &Journal) -> Self {
        if cfg.extension_catalog.is_empty() || db.needs_review() {
            return Self {
                releases: Vec::new(),
                reason: None,
            };
        }
        match Self::load(cfg) {
            Ok(releases) => Self {
                releases,
                reason: None,
            },
            Err(_) => {
                let reason = "Workspace extensions unavailable. Check the pinned release files and ssh-keygen.";
                eprintln!("{reason}");
                Self {
                    releases: Vec::new(),
                    reason: Some(reason),
                }
            }
        }
    }

    fn load(cfg: &Config) -> anyhow::Result<Vec<catalog::Release>> {
        ensure!(cfg.extension_catalog.len() <= 64, "too many extension pins");
        let mut releases = Vec::new();
        let mut seen = BTreeSet::new();
        for pin in &cfg.extension_catalog {
            let item = pin.load()?;
            let r = &item.desired.release;
            ensure!(
                seen.insert((r.plugin_id.clone(), r.artifact_digest.clone())),
                "duplicate extension"
            );
            releases.push(item);
        }
        Ok(releases)
    }
}

pub(super) fn routes(
    cfg: &Config,
    machines: Arc<Machines>,
    auth: SignIn,
    db: Journal,
    catalog: Catalog,
    root: crate::join::Joined,
    stop: tokio::sync::watch::Receiver<bool>,
) -> anyhow::Result<Router> {
    let offered = catalog.available();
    if !offered && cfg.extension_requests.is_empty() || db.needs_review() {
        return Ok(Router::new());
    }
    let releases = catalog.releases;
    db.write_with(|tx| {
        tx.execute_batch(SCHEMA)?;
        Ok(())
    })?;
    let state = Arc::new(Manager {
        auth,
        db,
        machines: machines.clone(),
        service: cfg.service_id.clone(),
        releases,
        plans: Mutex::default(),
    });
    let questions = request::routes(cfg, state.clone(), root, stop)?;
    if !offered {
        return Ok(questions);
    }
    machines.manages_extensions(&state);
    Ok(Router::new()
        .route("/v1/extension-management", get(list))
        .route(
            "/v1/extension-management/{machine}/{plugin}/history",
            get(history::list),
        )
        .route(
            "/v1/extension-management/{machine}/{plugin}/{action}",
            post(change),
        )
        .with_state(state)
        .merge(questions))
}
fn person(caller: Caller) -> Result<String> {
    match caller {
        Caller::Person { subject } => Ok(subject),
        Caller::AgentSession { .. } => Err(Code::FORBIDDEN),
    }
}
async fn list(
    State(m): State<Arc<Manager>>,
    Extension(caller): Extension<Caller>,
) -> Result<Response> {
    person(caller)?;
    if m.db.needs_review() {
        return Err(UNKNOWN);
    }
    let mut machines = BTreeMap::new();
    for id in m.machines.extension_machines() {
        let Some((mut data, plugins)) = m.machines.extension_inventory(&id) else {
            continue;
        };
        let mut targets = BTreeMap::new();
        let plugins = visible(plugins);
        for plugin in m
            .releases
            .iter()
            .map(|r| &r.desired.release.plugin_id)
            .chain(plugins.iter().map(|p| &p.plugin_id))
            .collect::<BTreeSet<_>>()
        {
            if let Ok((target, _)) = m.target(&id, plugin).await {
                targets.insert(plugin, digest(&target)?);
            }
        }
        data["plugins"] = json!(plugins);
        data["targets"] = json!(targets);
        machines.insert(id, data);
    }
    let plugins = m.releases.iter().map(|r| &r.public).collect::<Vec<_>>();
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"machines":machines,"plugins":plugins})),
    )
        .into_response())
}

impl Manager {
    async fn target(
        &self,
        machine: &str,
        plugin: &str,
    ) -> Result<(InstallTarget, Option<PluginInventory>)> {
        let query = InstallTargetQuery {
            schema: 1,
            machine_id: machine.into(),
            service_id: self.service.clone(),
            plugin_id: plugin.into(),
        };
        let expected = digest(&query)?;
        let request_id = nonce()?;
        let cmd = Cmd::ObservePluginInstallation {
            request_id: request_id.clone(),
            query: Box::new(query),
        };
        let Event::PluginInstallationTarget { observation, .. } = self
            .machines
            .extension_exchange(machine, request_id, cmd, REPLY, |_| Ok(None))
            .await?
        else {
            return Err(UNKNOWN);
        };
        let InstallTargetObservation::Observed {
            query_digest,
            admission_enabled: true,
            target,
        } = *observation
        else {
            return Err(STALE);
        };
        if query_digest != expected {
            return Err(STALE);
        }
        let (_, plugins) = self.machines.extension_inventory(machine).ok_or(UNKNOWN)?;
        let mut rows = plugins.into_iter().filter(|p| p.plugin_id == plugin);
        let row = rows.next();
        if rows.next().is_some() {
            return Err(STALE);
        }
        match (&target, &row) {
            (
                InstallTarget::Installed {
                    revision,
                    generation_digest,
                },
                Some(p),
            ) if p.plugin_kind.managed()
                && p.state == PluginInstallationState::Active
                && p.installation_revision.as_ref() == Some(revision)
                && &p.generation_digest == generation_digest => {}
            (InstallTarget::Vacant {} | InstallTarget::Removed { .. }, None) => {}
            _ => return Err(STALE),
        }
        Ok((target, row))
    }

    async fn confirm(&self, id: String, outcome: Value) -> Result<()> {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || history::complete(&db, &id, outcome))
            .await
            .map_err(|_| UNKNOWN)?
    }

    async fn send(
        &self,
        machine: &str,
        request: String,
        cmd: Cmd,
        approval: Approval,
    ) -> Result<Event> {
        let limit = match &cmd {
            Cmd::InstallPluginStep { step, .. }
                if step.plugin_kind == PluginKind::MachineBrowser =>
            {
                BROWSER_INSTALL + REPLY
            }
            _ => REPLY,
        };
        let platform = if let Cmd::InstallPluginStep { plugin, .. } = &cmd {
            let (current, _) = self.machines.extension_inventory(machine).ok_or(UNKNOWN)?;
            let release = self
                .releases
                .iter()
                .find(|r| r.desired.release == plugin.release)
                .ok_or(STALE)?;
            if !catalog::compatible(&release.public, &current) {
                return Err(STALE);
            }
            Some(current)
        } else {
            None
        };
        let auth = self.auth.clone();
        let db = self.db.clone();
        let (cmd, approval) = tokio::task::spawn_blocking(move || {
            approval.claim(&db, &cmd)?;
            Ok::<_, Code>((cmd, approval))
        })
        .await
        .map_err(|_| UNKNOWN)??;
        let db = self.db.clone();
        self.machines
            .extension_exchange(
                machine,
                request,
                cmd,
                limit,
                dispatch_guard(auth, approval, db, platform),
            )
            .await
    }
}

// The Machine invokes this under its connection lock immediately before
// enqueueing. Keep the registration lock until the command is handed over.
fn dispatch_guard(
    auth: SignIn,
    approval: Approval,
    db: Journal,
    platform: Option<Value>,
) -> impl FnOnce(&Value) -> Result<Option<std::fs::File>> {
    move |connected| {
        if platform.as_ref().is_some_and(|before| before != connected) {
            return Err(STALE);
        }
        let guard = auth.browser_registration().map_err(|_| UNKNOWN)?;
        approval.dispatches(&auth)?;
        if db.needs_review() {
            return Err(UNKNOWN);
        }
        Ok(Some(guard))
    }
}

fn verify_step<T: Serialize + PartialEq>(
    step: &T,
    reported: &T,
    request_digest: &str,
) -> Result<()> {
    if reported != step || request_digest != digest(step)? {
        return Err(UNKNOWN);
    }
    Ok(())
}

async fn change(
    State(m): State<Arc<Manager>>,
    Extension(caller): Extension<Caller>,
    Path((machine, plugin, action)): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(req): Json<ExtensionAction>,
) -> Result<Response> {
    // A page that leaves during a long installation must not lose its receipt.
    let approval = Approval::Browser(person(caller)?, headers);
    let done = tokio::spawn(apply(m, machine, plugin, action, approval, req))
        .await
        .map_err(|_| UNKNOWN)??;
    Ok(match done {
        Some(plan) => Json(plan).into_response(),
        None => Code::NO_CONTENT.into_response(),
    })
}

async fn apply(
    m: Arc<Manager>,
    machine: String,
    plugin: String,
    action: String,
    approval: Approval,
    req: ExtensionAction,
) -> Result<Option<Value>> {
    if m.db.needs_review() {
        return Err(UNKNOWN);
    }
    let auth = m.auth.clone();
    let (approval, deadline) = tokio::task::spawn_blocking(move || {
        let deadline = approval.deadline(&auth)?;
        Ok::<_, Code>((approval, deadline))
    })
    .await
    .map_err(|_| UNKNOWN)??;
    let expires_at_ms = match &approval {
        Approval::Browser(..) => now()
            .saturating_add(60_000)
            .min(deadline.saturating_mul(1000)),
        // The plan of an agent outlives the request that made it.
        Approval::Session(_) => now().saturating_add(agent::PLAN_MS),
    } as i64;
    let trusted = m
        .releases
        .iter()
        .any(|r| r.desired.release.plugin_id == plugin);
    if !trusted
        && !m
            .machines
            .extension_inventory(&machine)
            .is_some_and(|(_, rows)| visible(rows).iter().any(|r| r.plugin_id == plugin))
    {
        return Err(Code::NOT_FOUND);
    }
    let (target, current) = m.target(&machine, &plugin).await?;
    if digest(&target)? != req.target {
        return Err(STALE);
    }
    let person = approval.person()?;
    let request_id = nonce()?;
    match (action.as_str(), req.install, req.removal) {
        ("install", Some(ask), None) if matches!(approval, Approval::Browser(..)) => {
            if !(16..=128).contains(&ask.operation_id.len())
                || !ask
                    .operation_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            {
                return Err(Code::BAD_REQUEST);
            }
            let release = m
                .releases
                .iter()
                .find(|item| {
                    let r = &item.desired.release;
                    r.plugin_id == plugin
                        && r.plugin_version == ask.version
                        && r.artifact_digest == ask.digest
                })
                .ok_or(Code::NOT_FOUND)?;
            if current
                .as_ref()
                .is_some_and(|p| p.generation_digest == ask.digest)
            {
                return Err(STALE);
            }
            let desired = &release.desired;
            let expires_at_ms = if desired.release.plugin_kind == PluginKind::MachineBrowser {
                now()
                    .saturating_add(BROWSER_INSTALL.as_millis() as u64)
                    .min(deadline.saturating_mul(1000)) as i64
            } else {
                expires_at_ms
            };
            let step = InstallStep {
                schema: 1,
                operation_id: ask.operation_id,
                service_id: m.service.clone(),
                machine_id: machine.clone(),
                plan_digest: digest(&(&machine, &plugin, &target, &ask.digest))?,
                plugin_id: plugin.clone(),
                plugin_kind: desired.release.plugin_kind.clone(),
                plugin_version: ask.version,
                generation_digest: ask.digest,
                contract_fingerprint: desired.release.contract_fingerprint.clone(),
                envelope_digest: digest(desired)?,
                expected: target,
                expires_at_ms,
            };
            let cmd = Cmd::InstallPluginStep {
                request_id: request_id.clone(),
                step: Box::new(step.clone()),
                plugin: Box::new(desired.clone()),
            };
            let Event::PluginInstallationStep { observation, .. } =
                m.send(&machine, request_id, cmd, approval).await?
            else {
                return Err(UNKNOWN);
            };
            let InstallLookup::Found { receipt } = observation.result else {
                return Err(UNKNOWN);
            };
            verify_step(&step, &receipt.step, &receipt.request_digest)?;
            if !matches!(receipt.outcome, InstallOutcome::Applied { .. }) {
                return Err(UNKNOWN);
            }
            m.confirm(step.operation_id, json!(receipt.outcome)).await?;
        }
        ("uninstall-plan", None, None) => {
            return removal_plan(&m, person, (machine, plugin), current, target, expires_at_ms);
        }
        ("uninstall", None, Some(ask)) => {
            let step = {
                let mut plans = m.plans.lock().map_err(|_| UNKNOWN)?;
                // A wrong person does not use it up.
                match plans.remove(&ask.plan_id).ok_or(STALE)? {
                    (owner, step) if owner == person => step,
                    other => {
                        plans.insert(ask.plan_id, other);
                        return Err(STALE);
                    }
                }
            };
            let row = current.as_ref().ok_or(STALE)?;
            // As in the old Matrix no session ends with an extension, so there
            // is nothing to confirm. The Machine ends its own browsers.
            if step.machine_id != machine
                || step.plugin_id != plugin
                || step.expires_at_ms <= now() as i64
                || step.installation_revision != row.installation_revision
                || step.generation_digest != row.generation_digest
            {
                return Err(STALE);
            }
            let cmd = Cmd::UninstallPluginStep {
                request_id: request_id.clone(),
                step: Box::new(step.clone()),
            };
            let Event::PluginUninstallStep { observation, .. } =
                m.send(&machine, request_id, cmd, approval).await?
            else {
                return Err(UNKNOWN);
            };
            let StepLookup::Found { receipt } = observation.result else {
                return Err(UNKNOWN);
            };
            verify_step(&step, &receipt.step, &receipt.request_digest)?;
            if !matches!(receipt.outcome, StepOutcome::Applied {}) {
                return Err(UNKNOWN);
            }
            m.confirm(step.operation_id, json!(receipt.outcome)).await?;
        }
        _ => return Err(Code::BAD_REQUEST),
    }
    await_inventory(&m.machines, &machine, &plugin, current.as_ref()).await;
    Ok(None)
}

fn removal_plan(
    m: &Manager,
    person: String,
    (machine, plugin): (String, String),
    current: Option<PluginInventory>,
    target: InstallTarget,
    expires_at_ms: i64,
) -> Result<Option<Value>> {
    let row = current.ok_or(STALE)?;
    let plan_id = nonce()?;
    let step = UninstallStep {
        schema: 2,
        operation_id: plan_id.clone(),
        service_id: m.service.clone(),
        machine_id: machine.clone(),
        plan_digest: digest(&(&machine, &plugin, &target, &plan_id))?,
        plugin_id: plugin.clone(),
        plugin_version: row.plugin_version,
        generation_digest: row.generation_digest,
        installation_revision: row.installation_revision,
        contract_fingerprint: row.contract_fingerprint,
        expires_at_ms,
    };
    let mut plans = m.plans.lock().map_err(|_| UNKNOWN)?;
    plans.retain(|_, (_, s)| s.expires_at_ms > now() as i64);
    if plans.len() >= 128 {
        return Err(Code::TOO_MANY_REQUESTS);
    }
    plans.insert(plan_id.clone(), (person, step));
    Ok(Some(
        json!({"machine_id":machine,"plugin_id":plugin,"plan_id":plan_id,"affected_sessions":[],"active_session_ids":[],"warning":format!("Remove {plugin} from {machine}?")}),
    ))
}

async fn await_inventory(
    machines: &Machines,
    machine: &str,
    plugin: &str,
    current: Option<&PluginInventory>,
) {
    // The receipt can precede the inventory notification. Do not hand a
    // refreshing page the previous generation while the notice is in flight.
    for _ in 0..25 {
        if machines
            .extension_inventory(machine)
            .is_none_or(|(_, rows)| {
                rows.iter()
                    .find(|row| row.plugin_id == plugin)
                    .and_then(|row| row.installation_revision.as_ref())
                    != current.and_then(|row| row.installation_revision.as_ref())
            })
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[cfg(test)]
mod guards;
