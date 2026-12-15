//! Machine-local admission, shared by all Provider generations. A reservation
//! is an operation lifetime, not a task, socket, leader PID or Provider turn.

use anyhow::{Context as _, Result, ensure};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::watch;

use crate::cgroup::{Containment, ContainmentIdentity};
use crate::machine_protocol::account_admission::{
    AccountBusy, AdmissionState, CONTAINMENT_UNAVAILABLE, Holder, HolderKind, SerializedAccount,
};
use crate::provider_account::{ProviderAccountId, SessionAgentKey};

/// The auth/worker journals supply their existing exact-unit evidence;
/// the reservation store deliberately does not depend on their implementation.
pub trait ExitEvidence: Sync {
    fn confirm_unit<'a>(
        &'a self,
        unit: &'a str,
        cgroup: Option<&'a str>,
        stop: bool,
    ) -> impl std::future::Future<Output = Result<()>> + Send + 'a;
    fn reconcile_usage<'a>(
        &'a self,
        account: &'a ProviderAccountId,
    ) -> impl std::future::Future<Output = Result<()>> + Send + 'a;
    fn expected_unit_cgroup<'a>(
        &'a self,
        unit: &'a str,
    ) -> impl std::future::Future<Output = Result<Option<String>>> + Send + 'a;
    fn settle_worker_exit<'a>(
        &'a self,
        evidence: WorkerEvidence<'a>,
    ) -> impl std::future::Future<Output = Result<()>> + Send + 'a;
}

impl<T: ExitEvidence + Send> ExitEvidence for Arc<T> {
    async fn confirm_unit(&self, unit: &str, cgroup: Option<&str>, stop: bool) -> Result<()> {
        self.as_ref().confirm_unit(unit, cgroup, stop).await
    }
    async fn reconcile_usage(&self, account: &ProviderAccountId) -> Result<()> {
        self.as_ref().reconcile_usage(account).await
    }
    async fn expected_unit_cgroup(&self, unit: &str) -> Result<Option<String>> {
        self.as_ref().expected_unit_cgroup(unit).await
    }
    async fn settle_worker_exit(&self, evidence: WorkerEvidence<'_>) -> Result<()> {
        self.as_ref().settle_worker_exit(evidence).await
    }
}

pub struct WorkerEvidence<'a> {
    pub key: &'a SessionAgentKey,
    pub account: &'a SerializedAccount,
    pub launch_id: Option<uuid::Uuid>,
    pub containment: Option<&'a ContainmentIdentity>,
    pub systemd: bool,
}

mod policy;
mod reconcile;
mod stop;
mod store;
#[cfg(test)]
mod tests;

pub use policy::AdmissionPolicy;
pub use reconcile::{WORKER_DISPATCH_ENV, worker_unit_cgroup};
pub use stop::StopTicket;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Reservation {
    schema: u32,
    #[serde(flatten)]
    account: SerializedAccount,
    operation_id: String,
    fence: u64,
    holder_kind: HolderKind,
    session_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "crate::provider_account::is_legacy_agent"
    )]
    agent_no: Option<u32>,
    launch_id: Option<uuid::Uuid>,
    request_id: Option<String>,
    boot_id: uuid::Uuid,
    containment: Option<ContainmentIdentity>,
    systemd_unit: Option<String>,
    // A collector may own multiple services (including concurrent sidecars).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    helper_units: Vec<(String, String)>,
    #[serde(default)]
    systemd_cgroup: Option<String>,
    state: AdmissionState,
    #[serde(default)]
    replacing: bool,
    /// Unique dispatch identity of this worker unit, independent of the
    /// session's stable systemd name and the legacy worker journal.
    #[serde(default)]
    dispatch_id: Option<uuid::Uuid>,
}

impl Reservation {
    fn session_key(&self) -> Option<SessionAgentKey> {
        self.session_id
            .as_ref()
            .map(|session| SessionAgentKey::new(session, self.agent_no.unwrap_or(1)))
    }

    fn busy(&self) -> AccountBusy {
        AccountBusy {
            provider: self.account.provider.clone(),
            account_id: self.account.account_id.clone(),
            holder_kind: self.holder_kind,
            operation_id: self.operation_id.clone(),
        }
    }

    fn holder(&self) -> Holder {
        Holder {
            busy: self.busy(),
            fence: self.fence,
            state: self.state,
            replacing: self.replacing,
            session_id: self.session_id.clone(),
            launch_id: self.launch_id,
            request_id: self.request_id.clone(),
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.operation_id == other.operation_id && self.fence == other.fence
    }

    fn same_lifetime(&self, other: &Self) -> bool {
        self.same(other)
            && self.containment == other.containment
            && self.systemd_unit == other.systemd_unit
            && self.helper_units == other.helper_units
            && self.systemd_cgroup == other.systemd_cgroup
            && self.dispatch_id == other.dispatch_id
            && self.launch_id == other.launch_id
    }

    fn unbound(&self) -> bool {
        self.containment.is_none() && self.systemd_unit.is_none()
    }
}

#[derive(Default)]
struct KeyState {
    active: Vec<(u64, Arc<Activity>)>,
}

#[derive(Default)]
struct KeyGate {
    // A short record CAS; no await, process wait, stop, or auth/journal lock.
    state: Mutex<KeyState>,
    // Linearizes synchronous spawn with stop/replacement. The record mutex
    // is released before entering any other domain's launch journal.
    dispatch: Mutex<()>,
}

struct Activity {
    done: watch::Sender<bool>,
    cancel: watch::Sender<bool>,
}

impl Default for Activity {
    fn default() -> Self {
        Self {
            done: watch::channel(false).0,
            cancel: watch::channel(false).0,
        }
    }
}

struct Inner {
    root: PathBuf,
    gates: Mutex<HashMap<String, Arc<KeyGate>>>,
}

/// All scopes of one MachinePluginStore share this object. The existing
/// Machine Plugin journal owns the auth directory across resident processes.
#[derive(Clone)]
pub struct Admissions(Arc<Inner>);

impl Admissions {
    pub fn new(auth_root: &Path) -> Self {
        Self(Arc::new(Inner {
            root: auth_root.join("account-admissions"),
            gates: Mutex::default(),
        }))
    }

    fn gate(&self, key: &str) -> Arc<KeyGate> {
        self.0
            .gates
            .lock()
            .entry(key.to_owned())
            .or_default()
            .clone()
    }

    pub fn policy(&self, provider: &str, account: &ProviderAccountId) -> Result<AdmissionPolicy> {
        policy::policy(&self.0.root, &SerializedAccount::new(provider, account))
    }

    pub fn serialized_accounts(&self) -> Result<Vec<SerializedAccount>> {
        policy::accounts(&self.0.root)
    }

    pub fn query(&self, provider: &str, account: &ProviderAccountId) -> Result<Option<Holder>> {
        let key = policy::key(&SerializedAccount::new(provider, account));
        let gate = self.gate(&key);
        let _state = gate.state.lock();
        Ok(self.record(&key)?.map(|record| record.holder()))
    }

    pub fn reserve(
        &self,
        provider: &str,
        account: &ProviderAccountId,
        kind: HolderKind,
        operation: &str,
        session: Option<&SessionAgentKey>,
    ) -> Result<Option<Lease>> {
        let account = SerializedAccount::new(provider, account);
        self.claim(account, kind, operation, session, false)
    }

    /// Only the same Session can hand off its own worker reservation. A new
    /// fence revokes its predecessor's dispatch authority before any stop.
    pub fn replace_worker(
        &self,
        provider: &str,
        account: &ProviderAccountId,
        session: &SessionAgentKey,
    ) -> Result<Option<Lease>> {
        self.claim(
            SerializedAccount::new(provider, account),
            HolderKind::Worker,
            &uuid::Uuid::new_v4().to_string(),
            Some(session),
            true,
        )
    }

    fn claim(
        &self,
        account: SerializedAccount,
        kind: HolderKind,
        operation: &str,
        session: Option<&SessionAgentKey>,
        replace: bool,
    ) -> Result<Option<Lease>> {
        let key = policy::key(&account);
        let gate = self.gate(&key);
        let _dispatch = gate.dispatch.lock();
        let mut state = gate.state.lock();
        let existing = self.record(&key)?;
        if existing.is_none()
            && policy::policy(&self.0.root, &account)? == AdmissionPolicy::Concurrent
        {
            return Ok(None);
        }
        let boot_id = crate::boot_identity::current()?;
        let record = match existing {
            Some(old) if boot_id.is_some_and(|boot| old.boot_id != boot) => {
                self.remove(&key)?;
                None
            }
            record => record,
        };
        let mut record = if let Some(mut record) = record {
            if !replace
                || record.holder_kind != HolderKind::Worker
                || record.session_key().as_ref() != session
                || record.state == AdmissionState::Stopping
                || (record.replacing
                    && state
                        .active
                        .iter()
                        .any(|(f, a)| *f == record.fence && !*a.done.borrow()))
            {
                return Err(record.busy().into());
            }
            record.fence = self.next_fence(&key, record.fence)?;
            record.replacing = true;
            record
        } else {
            if policy::policy(&self.0.root, &account)? == AdmissionPolicy::Concurrent {
                return Ok(None);
            }
            Reservation {
                schema: 1,
                account,
                holder_kind: kind,
                operation_id: operation.to_owned(),
                fence: self.next_fence(&key, 0)?,
                session_id: session.map(|key| key.session_id().to_owned()),
                agent_no: session.and_then(|key| (key.agent_no() != 1).then_some(key.agent_no())),
                launch_id: None,
                request_id: (kind != HolderKind::Worker).then(|| operation.to_owned()),
                boot_id: boot_id.context("account admission boot identity unavailable")?,
                containment: None,
                systemd_unit: None,
                helper_units: Vec::new(),
                systemd_cgroup: None,
                state: AdmissionState::Reserved,
                replacing: false,
                dispatch_id: None,
            }
        };
        // The operation is never returned until both its fence and record
        // have reached durable storage.
        self.persist(&key, &record)?;
        state
            .active
            .retain(|(_, activity)| !*activity.done.borrow());
        for (_, prior) in &state.active {
            prior.cancel.send_replace(true);
        }
        let activity = Arc::new(Activity::default());
        state.active.push((record.fence, activity.clone()));
        let lease = Lease(Arc::new(LeaseInner {
            admissions: self.clone(),
            key,
            fence: record.fence,
            operation: std::mem::take(&mut record.operation_id),
            activity,
            replacement_effected: Default::default(),
            group: Mutex::default(),
        }));
        Ok(Some(lease))
    }

    pub fn login_holder(&self, request: &str) -> Result<Option<Holder>> {
        for key in self.keys()? {
            let gate = self.gate(&key);
            let _state = gate.state.lock();
            if let Some(record) = self.record(&key)?
                && record.holder_kind == HolderKind::Login
                && record.request_id.as_deref() == Some(request)
            {
                return Ok(Some(record.holder()));
            }
        }
        Ok(None)
    }

    pub fn worker_holder(&self, key: &SessionAgentKey) -> Result<Option<Holder>> {
        for account_key in self.keys()? {
            let gate = self.gate(&account_key);
            let _guard = gate.state.lock();
            if let Some(record) = self.record(&account_key)?
                && record.holder_kind == HolderKind::Worker
                && record.session_key().as_ref() == Some(key)
            {
                return Ok(Some(record.holder()));
            }
        }
        Ok(None)
    }
}

struct LeaseInner {
    admissions: Admissions,
    key: String,
    fence: u64,
    operation: String,
    activity: Arc<Activity>,
    replacement_effected: std::sync::atomic::AtomicBool,
    // Generic collectors and their sidecars share one pre-exec containment.
    group: Mutex<Option<Containment>>,
}

impl Drop for LeaseInner {
    fn drop(&mut self) {
        // A provider may still be running if this task was aborted. Only a
        // never-dispatched reservation can be released synchronously here.
        let _ = self.admissions.release_unstarted(
            &self.key,
            self.fence,
            &self.operation,
            !self
                .replacement_effected
                .load(std::sync::atomic::Ordering::Acquire),
        );
        self.activity.done.send_replace(true);
    }
}

#[derive(Clone)]
pub struct Lease(Arc<LeaseInner>);

impl Lease {
    pub fn owns_account(&self, provider: &str, account: &ProviderAccountId) -> bool {
        self.0.key == policy::key(&SerializedAccount::new(provider, account))
    }

    pub fn check_worker(
        &self,
        provider: &str,
        account: &ProviderAccountId,
        key: &SessionAgentKey,
    ) -> Result<()> {
        let gate = self.0.admissions.gate(&self.0.key);
        let _state = gate.state.lock();
        let record = self.current_locked()?;
        ensure!(
            self.owns_account(provider, account)
                && record.holder_kind == HolderKind::Worker
                && record.session_key().as_ref() == Some(key),
            "worker admission scope changed"
        );
        Ok(())
    }

    pub fn replacement_effected(&self) {
        self.0
            .replacement_effected
            .store(true, std::sync::atomic::Ordering::Release);
    }

    fn matching(&self, record: &Reservation) -> bool {
        record.fence == self.0.fence && record.operation_id == self.0.operation
    }

    fn current_locked(&self) -> Result<Reservation> {
        let record = self
            .0
            .admissions
            .record(&self.0.key)?
            .context("account admission cancelled")?;
        ensure!(
            self.matching(&record) && record.state != AdmissionState::Stopping,
            "account admission cancelled"
        );
        Ok(record)
    }

    pub fn check(&self) -> Result<()> {
        let gate = self.0.admissions.gate(&self.0.key);
        let _guard = gate.state.lock();
        self.current_locked().map(drop)
    }

    pub fn replacement(&self) -> Result<bool> {
        let gate = self.0.admissions.gate(&self.0.key);
        let _guard = gate.state.lock();
        Ok(self.current_locked()?.replacing)
    }

    /// Dispatch an already-contained native command or worker. The caller
    /// prepares containment before entering this synchronous boundary. A
    /// stopping fence cannot interleave between record commit and spawn.
    pub fn spawn_bound<T>(
        &self,
        identity: &ContainmentIdentity,
        unit: Option<(&str, Option<&str>)>,
        dispatch_id: Option<uuid::Uuid>,
        spawn: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let gate = self.0.admissions.gate(&self.0.key);
        let _dispatch = gate.dispatch.lock();
        self.bind_locked(&gate, identity, unit, dispatch_id)?;
        spawn()
    }

    fn bind_locked(
        &self,
        gate: &KeyGate,
        identity: &ContainmentIdentity,
        unit: Option<(&str, Option<&str>)>,
        dispatch_id: Option<uuid::Uuid>,
    ) -> Result<()> {
        let _state = gate.state.lock();
        let mut record = self.current_locked()?;
        ensure!(!record.replacing, "account predecessor exit unconfirmed");
        ensure!(
            record.boot_id == identity.boot(),
            "containment boot mismatch"
        );
        ensure!(
            record
                .containment
                .as_ref()
                .is_none_or(|old| old == identity),
            "account already owns another process tree"
        );
        record.containment = Some(identity.clone());
        record.systemd_unit = unit.map(|(name, _)| name.to_owned());
        record.systemd_cgroup = unit.and_then(|(_, path)| path.map(str::to_owned));
        record.dispatch_id = dispatch_id;
        record.state = AdmissionState::Spawned;
        self.0.admissions.persist(&self.0.key, &record)
    }

    pub fn note_worker_launch(&self, launch: Option<uuid::Uuid>) -> Result<()> {
        let gate = self.0.admissions.gate(&self.0.key);
        let _guard = gate.state.lock();
        let mut record = self.current_locked()?;
        record.launch_id = launch;
        self.0.admissions.persist(&self.0.key, &record)
    }

    pub fn cancelled(&self) -> watch::Receiver<bool> {
        self.0.activity.cancel.subscribe()
    }

    /// Persist the service before any client can submit it. A concurrent
    /// stop fences spawn_collector through the same dispatch lock.
    pub(crate) fn bind_helper(&self, unit: &str, cgroup: &str) -> Result<()> {
        let gate = self.0.admissions.gate(&self.0.key);
        let _dispatch = gate.dispatch.lock();
        let _state = gate.state.lock();
        let mut record = self.current_locked()?;
        ensure!(
            !record.replacing && !record.helper_units.iter().any(|(u, _)| u == unit),
            "helper already bound or fenced"
        );
        record
            .helper_units
            .push((unit.to_owned(), cgroup.to_owned()));
        self.0.admissions.persist(&self.0.key, &record)
    }

    /// Generic runner and sidecar spawn. A shared operation tree is created
    /// before the first spawn and all later commands join it in pre-exec.
    pub fn spawn_collector(
        &self,
        command: &mut tokio::process::Command,
    ) -> Result<tokio::process::Child> {
        let gate = self.0.admissions.gate(&self.0.key);
        let _dispatch = gate.dispatch.lock();
        self.check()?;
        let mut group = self.0.group.lock();
        if let Some(group) = group.as_ref() {
            group
                .attach(command)
                .map_err(|_| anyhow::anyhow!(CONTAINMENT_UNAVAILABLE))?;
        } else {
            *group = Some(
                Containment::prepare(command)
                    .map_err(|_| anyhow::anyhow!(CONTAINMENT_UNAVAILABLE))?,
            );
        }
        self.bind_locked(&gate, group.as_ref().unwrap().identity(), None, None)?;
        command
            .spawn()
            .map_err(|_| anyhow::anyhow!(CONTAINMENT_UNAVAILABLE))
    }
}

tokio::task_local! {
    static CURRENT: Option<Lease>;
}

pub async fn scope<T>(lease: Option<Lease>, future: impl std::future::Future<Output = T>) -> T {
    CURRENT.scope(lease, future).await
}

/// Worker startup/fallback and the reaper share a lease. Drop each task-local
/// scope before giving up its last ownership so the final participant can
/// settle a fast exit without waiting for the periodic reconciler.
pub async fn worker_scope<T>(
    lease: Option<Lease>,
    providers: &impl ExitEvidence,
    future: impl std::future::Future<Output = T>,
) -> T {
    let result = scope(lease.clone(), future).await;
    settle_worker(lease, providers).await;
    result
}

pub async fn settle_worker(lease: Option<Lease>, providers: &impl ExitEvidence) {
    if let Some(lease) = lease {
        lease.finish_worker(providers).await;
    }
}

pub fn current() -> Option<Lease> {
    CURRENT.try_with(Clone::clone).ok().flatten()
}

pub fn busy(error: &anyhow::Error) -> Option<AccountBusy> {
    error.downcast_ref::<AccountBusy>().cloned()
}

impl crate::plugin_process::ContainedPluginSpawn for Lease {
    fn spawn_contained(
        &self,
        command: &mut tokio::process::Command,
    ) -> Result<tokio::process::Child> {
        self.spawn_collector(command)
    }
}

/// The ordinary runner remains exactly the same when no reservation is in
/// scope. A serialized invocation cannot enter the best-effort spawn branch.
pub async fn run_plugin(
    program: &str,
    args: &[String],
    input: &[u8],
    environment: &std::collections::BTreeMap<String, String>,
    on_started: impl FnOnce(),
) -> std::result::Result<
    crate::plugin_process::PluginCommandOutput,
    crate::plugin_process::PluginCommandFailure,
> {
    run_plugin_with_timeout(
        program,
        args,
        input,
        crate::plugin_process::PLUGIN_COMMAND_TIMEOUT,
        environment,
        |_| on_started(),
    )
    .await
}

/// As [`run_plugin`] with an operation-scoped command timeout.
pub async fn run_plugin_with_timeout(
    program: &str,
    args: &[String],
    input: &[u8],
    timeout: std::time::Duration,
    environment: &std::collections::BTreeMap<String, String>,
    on_started: impl FnOnce(Option<u32>),
) -> std::result::Result<
    crate::plugin_process::PluginCommandOutput,
    crate::plugin_process::PluginCommandFailure,
> {
    let lease = current();
    crate::plugin_process::run_plugin_command_with_containment_timeout_on_started(
        program,
        args,
        input,
        timeout,
        environment,
        lease
            .as_ref()
            .map(|l| l as &dyn crate::plugin_process::ContainedPluginSpawn),
        on_started,
    )
    .await
}

pub async fn finite<T>(
    lease: Option<Lease>,
    store: &impl ExitEvidence,
    future: impl std::future::Future<Output = T>,
) -> T {
    let result = scope(lease.clone(), future).await;
    if let Some(lease) = lease
        && let Err(error) = lease.finish(store).await
    {
        tracing::warn!(%error, "retaining account admission until confirmed tree exit");
    }
    result
}

impl Admissions {
    /// A peer below the feature gate cannot use a serialized profile. A
    /// disappearing policy file also cannot erase an unresolved holder.
    pub fn reserve_for_protocol(
        &self,
        protocol: u16,
        provider: &str,
        account: &ProviderAccountId,
        kind: HolderKind,
        operation: &str,
    ) -> Result<Option<Lease>> {
        if protocol < crate::machine_protocol::SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION
            && (self.policy(provider, account)? == AdmissionPolicy::Serialized
                || self.query(provider, account)?.is_some())
        {
            anyhow::bail!(crate::machine_protocol::account_admission::CAPABILITY_MISSING);
        }
        self.reserve(provider, account, kind, operation, None)
    }
}

impl Lease {
    pub async fn before_worker_spawn(&self, providers: &impl ExitEvidence) -> Result<()> {
        let needs_advance = {
            let gate = self.0.admissions.gate(&self.0.key);
            let _state = gate.state.lock();
            let record = self.current_locked()?;
            record.replacing || !record.unbound()
        };
        if needs_advance {
            self.advance(providers).await?;
        }
        Ok(())
    }

    pub async fn finish_worker(self, providers: &impl ExitEvidence) {
        // A startup/fallback task may still own the reservation. Its reaper
        // must not publish a free account between failed and replacement runs.
        // Consuming Arc::into_inner, rather than observing strong_count, also
        // elects exactly one last owner when two participants finish together.
        if let Some(inner) = Arc::into_inner(self.0)
            && let Err(error) = Self(Arc::new(inner))
                .finish_worker_lifetime(providers)
                .await
        {
            tracing::debug!(%error, "retaining worker admission for reconciliation");
        }
    }
}
