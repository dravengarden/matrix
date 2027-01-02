//! Native intake, followed by Pack decisions and separate, numbered dispatch.
//! Only the fixture transport is enabled until the Machine can prove a start.
mod account;
mod activity;
pub(crate) mod agent_defaults;
pub mod agent_use;
mod automations;
pub(crate) use control::create::plan_preset;
mod call_presets;
mod call_visibility;
pub mod calls;
mod calls_notice;
pub mod control;
mod delivery_policy;
mod direct;
mod documents;
mod handoff;
mod inheritance;
mod library;
mod linked;
mod observations;
pub(crate) mod order;
mod paid_models;
mod pins;
mod placement;
pub mod present;
pub(crate) mod profiles;
pub(crate) mod project;
pub(crate) mod restored;
mod resubmit;
pub mod return_check;
pub mod route_review;
mod session_tools;
pub(crate) mod shelved;
mod side;
pub mod skills;
mod timers;
pub use account::{AccountRefusal, PrivatePlacement, account_policy, account_refusal};
use ledger::Kept as _;
mod actor;
mod again;
mod answers;
mod anyway;
mod apart;
mod body;
mod check_policy;
mod commands;
mod dismiss;
mod dispatch;
mod machine;
pub(crate) mod manage;
pub(crate) mod models;
pub(crate) mod modes;
pub(crate) mod quota;
pub(crate) mod renewal;
mod renewed;
pub(crate) mod traces;
mod usage;
pub(crate) mod usage_totals;
pub use machine::{MachineJournal, MachineRoute};
pub(crate) use machine::{forget_load_readings, storage as machine_storage};
mod content;
mod end;
mod events;
mod explain;
pub(crate) mod facts;
mod folder_defaults;
mod folder_erase;
mod folder_trash;
mod folders;
mod fork;
pub(crate) mod form;
mod idle;
mod image_cleanup;
mod obsolete;
mod provider;
mod purge;
mod trash_family;
mod trash_waits;
pub(crate) use purge::Remains;
#[cfg(test)]
pub(crate) use purge::tests::Shelf;
mod roll;
mod sidebar;
mod sleep;
mod wait;
mod waking;
pub use provider::ProviderKind;
pub use purge::finish_deletions;
mod automatic;
mod clearing;
mod delivery;
mod draft_move;
mod draft_order;
mod drafts;
pub(crate) mod memory;
mod pause_mark;
mod pausing;
mod provider_update;
mod queue;
mod queue_lease;
mod receipt;
mod recovery;
mod reload;
mod remains;
mod reply;
mod resume;
mod states;
mod steer_source;
pub use dispatch::Reservation;
pub(crate) use dispatch::chunk;
mod growing;
#[cfg(test)]
mod gui_read;
mod options;
mod person_send;
mod reads;
mod search;
mod steer;
mod summary;
mod transfer;
pub(crate) mod uploads;
mod view;
pub(crate) mod widgets;
mod wrap;

use crate::{
    generated::*,
    http::{Backend, Caller},
    problem,
};
use a::Ledger;
use actor_contract as a;
use anyhow::{Context, Result, bail, ensure};
use ledger::Journal;
use pack_host::{Catalog, Pinned};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

/// Trusted admission snapshot for intake. The writer separately checks authority.
#[derive(Clone, Copy)]
pub enum StartGate {
    Open,
    Held,
    /// Keep a first start pending until the authority opens.
    AccountHold,
    /// A configured account still needs a matching Machine login receipt.
    LoginPending,
    /// It was signed out. Only a person can sign in again.
    LoginLost,
    Spacing,
    Brake,
    /// UTC deadline for a timed crash brake.
    CrashUntil(u64),
}

type Places = dyn Fn(&str) -> Result<Vec<String>, account_authority::Reason> + Send + Sync;

#[derive(Clone)]
pub struct Joined {
    pub(crate) traces: Option<traces::Traces>,
    push: Option<session_push::Push>,
    db: Journal,
    catalog: Arc<Catalog>,
    scope: String,
    original: String,
    members: Arc<BTreeMap<String, (String, Joined)>>,
    selected: Option<String>,
    directory_root: bool,
    pub review_routing: bool,
    pub(crate) agent_profiles: bool,
    pub settings_agents: bool,
    pub session_tiers: bool,
    pub settings_integration: bool,
    roots: Arc<std::sync::RwLock<Option<project::Roots>>>,
    projects: Option<Arc<BTreeMap<String, project::Project>>>,
    gateway_account: bool,
    own_subscription: bool,
    provider_kinds: Arc<BTreeMap<String, ProviderKind>>,
    person_prompts: bool,
    session_options: bool,
    access_modes: bool,
    offers: manage::Offers,
    pub(crate) installed_update: Option<(String, String)>,
    pub(crate) auto_machine: Option<String>,
    pub(crate) memory: Option<Arc<memory::Memory>>,
    /// Also on the service of all accounts, which answers the settings.
    pub(crate) memory_defaults: Arc<memory::Defaults>,
    steering: bool,
    uploads: bool,
    link_owner: Option<String>,
    pub(crate) automation_account: Option<(String, String)>,
    idle_delay: Option<std::time::Duration>,
    everyday: matrix_config::Handle,
    person_window: std::time::Duration,
    runtime: Arc<aside::Mutex<wait::Runtime>>,
    /// What the last pass of this account left out.
    faults: apart::Faults,
    idle_plugins: std::collections::BTreeSet<String>,
    confirmed_credential: Arc<renewed::Confirmed>,
    login_generation: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    first_login: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    vault: bool,
    native_numbers: Arc<std::collections::BTreeSet<u64>>,
    notice_gate: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    notice_places: Arc<Places>,
    gate: Arc<dyn Fn(&str) -> StartGate + Send + Sync>,
    now: Arc<dyn Fn() -> u64 + Send + Sync>,
    recovered: Option<Arc<tokio::sync::Notify>>,
    pub(crate) floor: Arc<std::sync::OnceLock<machine_link::FloorCheck>>,
    /// Whether the Machine has a line now.
    pub(crate) line: Arc<std::sync::OnceLock<machine_link::LineCheck>>,
    /// When this process first looked after the open calls.
    looked: Arc<std::sync::OnceLock<u64>>,
    paid_ready: Arc<aside::Mutex<Option<machine_link::CheckReady>>>,
    absence: Arc<aside::Mutex<Option<machine_link::CheckGone>>>,
    pub(crate) notices: order::Notices,
    /// Set on a copy: what the ledger does not tell about a session.
    pub(crate) copied: Option<Arc<facts::Store>>,
    dispatch: Arc<tokio::sync::Notify>,
    chunks: Arc<tokio::sync::Notify>,
    active: Arc<Active>,
    full: Arc<dyn Fn() -> bool + Send + Sync>,
    erased: purge::Fresh,
    /// One of them takes what is left of the deletions.
    settling: Arc<aside::Mutex<()>>,
    observed: purge::Observed,
    pub(crate) execution: Option<Arc<crate::execution::Network>>,
    /// The same for the service as a whole, which deletes for every account.
    relay: Option<Arc<crate::execution::Network>>,
    /// The Machine of the workers, where the files are on another one.
    head: Option<Arc<str>>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Registration {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delegation: Option<control::create::Delegation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
    owner: Principal,
    provider: String,
    digest: String,
    creation: String,
    #[serde(default)]
    idle_restart: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
enum Principal {
    Person(String),
    Agent(String),
    // Private to the scheduler. The identity is one run, never its approver.
    Automation { run: String, approver: String },
}

impl Principal {
    fn automated(&self) -> bool {
        matches!(self, Self::Automation { .. })
    }
    // A person may inspect and manage their runs. The run cannot act as that person.
    fn manager(&self) -> Option<&str> {
        match self {
            Self::Automation { approver, .. } | Self::Person(approver) => Some(approver),
            Self::Agent(_) => None,
        }
    }

    fn managed_by(&self, caller: &Self) -> bool {
        matches!(caller, Self::Person(subject) if caller.signed_in() &&
            self.manager().is_none_or(|owner| owner == subject))
    }

    fn signed_in(&self) -> bool {
        matches!(self, Self::Person(subject) if !subject.trim().is_empty() && subject.len() <= 512)
    }

    fn sender(&self) -> &'static str {
        match self {
            Self::Person(_) => "person",
            Self::Agent(_) | Self::Automation { .. } => "agent",
        }
    }
    pub(super) fn by(&self) -> account_authority::By {
        match self {
            Self::Person(_) => account_authority::By::Person,
            Self::Agent(_) | Self::Automation { .. } => account_authority::By::Program,
        }
    }
}

const BUSY: &str = "not accepted: session busy, retry with the same operation ID";
const CHANGED: &str = "not accepted: session changed, retry with the same operation ID";
const PENDING: &str = "not accepted: previous input still pending, command not sent";

fn key(session: &str) -> String {
    format!("session:{session}")
}
fn command(id: &str) -> String {
    format!("command:{id}")
}

#[derive(Clone)]
struct Intake {
    pause_mark: Option<String>,
    order: pausing::Order,
    fingerprint: Option<String>,
    retry_fence: Option<String>,
    /// A waiting text that goes first only while this turn runs.
    wrap: Option<DeliveryTarget>,
    creation_title: Option<Title>,
    sources: LinkedSources,
    profile: Option<AgentRef>,
    more: Option<uploads::More>,
    draft: Option<DraftMark>,
    answer: Option<String>,
    call: Option<calls::Record>,
    widget: Option<widgets::Click>,
    notice: Option<calls_notice::Notice>,
    control: Option<control::Order>,
    initial: serde_json::Map<String, Value>,
    limited: bool,
    edit: Option<Request>,
    restart: Option<resume::Restart>,
    input: a::Input,
    registration: Registration,
    caller: Principal,
    id: String,
    create: bool,
    fork: Option<fork::Order>,
    stop: Option<String>,
    choice: Option<QueueChoice>,
}

impl Intake {
    /// The person for whom a session asks, or who asked.
    fn author(&self) -> &Principal {
        match &self.control {
            Some(_) => &self.registration.owner,
            None => &self.caller,
        }
    }
}

impl Intake {
    /// Who asked for it. A session acts with the rights of its owner, but
    /// under its own name.
    fn sender(&self) -> Principal {
        self.control.as_ref().map_or_else(
            || self.caller.clone(),
            |order| Principal::Agent(order.caller.clone()),
        )
    }
}

/// So many pages of a session list at once. All reads share one connection, and
/// threads that take it from each other for every short read are slower.
static LISTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

impl Joined {
    pub(crate) fn with_traces(mut self, traces: Option<traces::Traces>) -> Self {
        self.traces = traces;
        self
    }
    pub(crate) fn with_profiles(mut self, on: bool) -> Self {
        self.agent_profiles = on;
        self
    }
    /// The fixture routes one host-approved account per journal.
    pub fn new(db: Journal, catalog: Arc<Catalog>, scope: String) -> Self {
        let service = Self {
            traces: None,
            push: None,
            now: Arc::new(|| {
                clock::wall()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    .try_into()
                    .unwrap_or(u64::MAX)
            }),
            floor: Default::default(),
            line: Default::default(),
            looked: Default::default(),
            paid_ready: Default::default(),
            absence: Default::default(),
            notices: order::Notices::new(),
            copied: None,
            faults: Default::default(),
            dispatch: Arc::default(),
            chunks: Arc::default(),
            recovered: None,
            active: Arc::default(),
            full: Arc::new(|| false),
            erased: Default::default(),
            settling: Default::default(),
            observed: Default::default(),
            execution: None,
            relay: None,
            head: None,
            db,
            catalog,
            original: scope.clone(),
            scope,
            members: Default::default(),
            selected: None,
            directory_root: false,
            review_routing: false,
            agent_profiles: false,
            settings_agents: false,
            session_tiers: false,
            settings_integration: false,
            roots: Default::default(),
            projects: None,
            gateway_account: false,
            own_subscription: false,
            provider_kinds: Arc::default(),
            person_prompts: false,
            session_options: false,
            access_modes: false,
            offers: Default::default(),
            installed_update: None,
            auto_machine: None,
            memory: None,
            memory_defaults: Arc::default(),
            steering: false,
            uploads: false,
            link_owner: None,
            automation_account: None,
            idle_delay: None,
            everyday: matrix_config::Handle::new(matrix_config::Config::defaults(
                matrix_config::Scope::Service,
            )),
            person_window: person_send::WINDOW,
            runtime: Default::default(),
            idle_plugins: Default::default(),
            confirmed_credential: Arc::new(|| None),
            login_generation: Arc::new(|| None),
            first_login: Arc::new(|| None),
            vault: false,
            native_numbers: Arc::default(),
            notice_gate: Arc::new(|_| true),
            notice_places: Arc::new(|_| Ok(Vec::new())),
            gate: Arc::new(|_| StartGate::Held),
        };
        service.check_pending();
        service
    }
    /// Select a fixed route before creating any Machine journals.
    pub fn with_execution(mut self, target: crate::execution::Target) -> Result<Self> {
        ensure!(self.execution.is_none(), "execution already configured");
        let network =
            crate::execution::Network::new(self.db.clone(), target, self.original.clone())?;
        network.register(&self.scope, self.dispatch.clone())?;
        self.execution = Some(Arc::new(network));
        Ok(self)
    }
    pub(crate) fn with_relay(mut self, network: &Arc<crate::execution::Network>) -> Self {
        self.relay = Some(network.clone());
        self
    }
    /// What closes the workspace of any session on another Machine.
    fn closer(&self) -> Option<&Arc<crate::execution::Network>> {
        self.relay.as_ref().or(self.execution.as_ref())
    }
    /// Workers of this account run on `machine`, their files and commands are
    /// where the project is. Before the projects are given.
    pub(crate) fn with_head(
        mut self,
        network: &Arc<crate::execution::Network>,
        machine: &str,
    ) -> Result<Self> {
        ensure!(self.execution.is_none(), "execution already configured");
        network.register(&self.scope, self.dispatch.clone())?;
        self.execution = Some(network.clone());
        self.head = Some(machine.into());
        Ok(self)
    }
    /// The accounts that take new work when nobody names one. The program runs
    /// beside the files if it can: only an account that is not signed in or not
    /// admitted there gives way to one on a worker Machine without files.
    fn nearest(all: Vec<&Self>) -> Vec<&Self> {
        let ready = |s: &&&Self| !matches!((s.gate)(""), StartGate::Held | StartGate::LoginPending);
        let (beside, away): (Vec<_>, Vec<_>) = all.into_iter().partition(|s| s.head.is_none());
        if beside.is_empty()
            || (!beside.iter().any(|s| ready(&s)) && away.iter().any(|s| ready(&s)))
        {
            away
        } else {
            beside
        }
    }
    /// A code Machine of its own, which runs no worker and shows no project.
    pub(super) fn dedicated_relay(&self) -> bool {
        self.execution.as_ref().is_some_and(|n| n.dedicated())
    }
    pub(crate) fn attach_execution(
        mut self,
        target: &crate::execution::Target,
        machine: &str,
        provider: &str,
        shared: &mut Option<Arc<crate::execution::Network>>,
    ) -> Result<Self> {
        if !target.routes(machine, provider) {
            return Ok(self);
        }
        if let Some(network) = shared {
            network.register(&self.scope, self.dispatch.clone())?;
            self.execution = Some(network.clone());
        } else {
            self = self.with_execution(target.clone())?;
            *shared = self.execution.clone();
        }
        Ok(self)
    }
    pub(crate) fn hosted(mut self, original: &str) -> Self {
        self.original = original.to_owned();
        self.recovered = Some(Arc::default());
        self
    }
    pub(crate) fn provider_id(&self, session: &str) -> Result<String> {
        Ok(self.registration(session)?.provider)
    }
    pub(crate) fn recovered(&self) {
        if let Some(done) = &self.recovered {
            done.notify_waiters();
        }
    }
    // A command can arrive while the actor still owes the preceding result.
    // Wait before intake, never resubmit the command or skip the head.
    async fn wait_for_input(&self, actor: &str) -> Result<()> {
        let Some(done) = &self.recovered else {
            return Ok(());
        };
        if wait::IN_PASS.try_with(|()| ()).is_ok() {
            ensure!(self.db.next(actor, (self.now)())?.is_none(), BUSY);
            return Ok(());
        }
        // A wake for nothing would repeat a pass that fails here without a pause.
        if self.db.next(actor, (self.now)())?.is_none() {
            return Ok(());
        }
        self.wake_dispatch();
        let drain = async {
            let mut head = None;
            loop {
                let next = done.notified();
                let Some((id, _)) = self.db.next(actor, (self.now)())? else {
                    return Ok::<_, anyhow::Error>(());
                };
                // One pass takes one input. Another can fall due during it.
                if head.replace(id.clone()).is_some_and(|last| last != id) {
                    self.wake_dispatch();
                }
                // A pass does not see what came after it began.
                let pass = std::time::Duration::from_millis(25);
                if clock::timeout(pass, next).await.is_err() {
                    self.wake_dispatch();
                }
            }
        };
        clock::timeout(std::time::Duration::from_secs(1), drain)
            .await
            .map_err(|_| anyhow::anyhow!(PENDING))??;
        Ok(())
    }
    /// Opt in on a member before assembling the directory. Closing intake
    /// does not revoke an already accepted command.
    pub fn with_push(mut self, push: Option<session_push::Push>) -> Self {
        self.push = push;
        self
    }

    pub fn with_person_prompts(mut self) -> Self {
        self.person_prompts = true;
        self
    }

    /// Whether the Machine has a line. The host names its own.
    #[must_use]
    pub fn with_line(self, line: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        let _ = self.line.set(Arc::new(line));
        self
    }

    pub fn with_notice_gate(mut self, gate: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        self.notice_gate = Arc::new(gate);
        self
    }
    /// The sessions that hold every place, if a notice lacks nothing but one.
    /// Otherwise why it waits.
    pub fn with_notice_places(
        mut self,
        places: impl Fn(&str) -> Result<Vec<String>, account_authority::Reason> + Send + Sync + 'static,
    ) -> Self {
        self.notice_places = Arc::new(places);
        self
    }
    /// One service clock for command deadlines and the dispatcher.
    pub fn with_clock(mut self, now: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        self.now = Arc::new(now);
        self
    }
    /// Install only after opening the authority with a checked private placement.
    /// Without a host-supplied gate, both new and recovered starts stay held.
    pub fn with_admission(
        mut self,
        gate: impl Fn(&str) -> StartGate + Send + Sync + 'static,
    ) -> Self {
        self.gate = Arc::new(gate);
        self
    }

    fn find_registration(&self, session: &str) -> Result<Option<Registration>> {
        self.db.read_with(|tx| Self::registration_in(tx, session))
    }

    fn registration_in(
        tx: &rusqlite::Transaction<'_>,
        session: &str,
    ) -> Result<Option<Registration>> {
        use rusqlite::OptionalExtension;
        let bytes = tx
            .kept_row(
                "SELECT registration FROM service_sessions WHERE session=?",
                [session],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .optional()?;
        Ok(bytes.map(|b| serde_json::from_slice(&b)).transpose()?)
    }

    fn provider(&self, reg: &Registration) -> Result<Pinned> {
        self.check_provider(reg)?;
        let pin = self.catalog.pin(&reg.provider)?;
        ensure!(
            pin.digest() == reg.digest && pin.manifest().machine_program.is_some(),
            "unavailable provider"
        );
        Ok(pin)
    }

    fn repeated(&self, session: &str, command: &Intake) -> Result<bool> {
        let Some(previous) = self.db.item(&key(session), &command.id)? else {
            return Ok(false);
        };
        ensure!(
            (!command.create || self.registration(session)?.scope == command.registration.scope)
                && (!command.create
                    || self.db.read_with(|tx| {
                        Ok(linked::ids(tx, session)? == command.sources
                            && summary::same_title(tx, session, command.creation_title.as_deref())?)
                    })?)
                && (!command.create
                    || self.db.read_with(|tx| profiles::binding(tx, session))? == command.profile)
                && previous.input == command.input
                && self
                    .db
                    .read_with(|tx| form::stored(tx, session, &command.id))?
                    == command.answer
                && self.command_sender(session, &command.id, None)? == command.sender(),
            "operation conflict"
        );
        Ok(true)
    }

    async fn accept(&self, caller: Principal, request: &Request) -> Result<Response> {
        if caller.signed_in()
            && self.recovered.is_some()
            && let Some((_, session)) = request.key()
        {
            return self
                .admit(session, || {
                    self.accept_with(caller.clone(), request, None, None, None)
                })
                .await;
        }
        self.accept_with(caller, request, None, None, None).await
    }
    async fn accept_with(
        &self,
        caller: Principal,
        request: &Request,
        call: Option<calls::Record>,
        notice: Option<calls_notice::Notice>,
        fork: Option<fork::Order>,
    ) -> Result<Response> {
        self.accept_all(caller, request, call, notice, fork, None)
            .await
    }
    async fn accept_all(
        &self,
        caller: Principal,
        request: &Request,
        call: Option<calls::Record>,
        notice: Option<calls_notice::Notice>,
        fork: Option<fork::Order>,
        control: Option<control::Order>,
    ) -> Result<Response> {
        let (op, session) = request.key().context("expected command")?;
        // Everything else tells a notice by this prefix.
        ensure!(
            notice.is_some() || !op.starts_with("notice:"),
            "not accepted: reserved operation"
        );
        let mut registration = self.find_registration(session)?;
        let drawing = call.as_ref().is_some_and(calls::Record::draws);
        let create = matches!(request, Request::Create(_));
        if let Request::Create(c) = request
            && registration.is_none()
        {
            ensure!(
                !self.db.read_with(|tx| purge::deleted(tx, session))?,
                "not accepted: this session was deleted permanently"
            );
            ensure!(
                session.starts_with("n-") && session.len() > 2,
                "invalid session"
            );
            ensure!(
                caller.signed_in() || !self.person_only(&c.provider, None),
                "person required"
            );
            // The session that gave the order, never the person it works for.
            let starter = (control.as_ref()).map_or_else(|| caller.clone(), control::Order::by);
            if !starter.signed_in() {
                let source = fork.as_ref().map(|order| &order.q);
                let answered =
                    (call.as_ref()).map_or(agent_use::Answered::Nothing, calls::Record::answered);
                self.may_begin(&starter, c, source, answered)?;
            }
            if !(self.gateway_account && c.provider == "claude-deepseek") {
                Self::check_name(&c.provider)?;
            }
            let provider = self.catalog.pin(&c.provider)?;
            registration = Some(Registration {
                delegation: match control.as_ref().and_then(|o| o.place.as_ref()) {
                    Some(control::create::Place::Delegate(task, _)) => Some(task.clone()),
                    _ => None,
                },
                scope: self.create_scope(c)?,
                owner: match &control {
                    Some(order) => self.registration(&order.caller)?.owner,
                    None => caller.clone(),
                },
                provider: c.provider.clone(),
                digest: provider.digest().into(),
                creation: op.into(),
                idle_restart: !caller.automated()
                    && idle::permits_idle(&c.provider)
                    && !self.person_only(&c.provider, Some(provider.digest()))
                    && self.idle_plugins.contains(provider.digest()),
            });
        }
        if let Some(run) = registration.as_ref().filter(|r| r.owner.automated()) {
            ensure!(
                (matches!(&caller, Principal::Automation {run,..} if run == session)
                    && create
                    && call.is_none()
                    && notice.is_none()
                    && fork.is_none())
                    || (run.owner.managed_by(&caller) && matches!(request, Request::Stop(_))),
                "not accepted: an automation has only its approved prompt"
            );
        }
        let editing = matches!(
            request,
            Request::Withdraw(_)
                | Request::Replace(_)
                | Request::Reorder(_)
                | Request::SendNow(_)
                | Request::Clear(_)
        );
        ensure!(!editing || caller.signed_in(), "person required");
        let reg = registration
            .as_mut()
            .filter(|r| {
                editing
                    || r.owner == caller
                    || ((notice.is_some() || control.is_some())
                        && r.owner.signed_in()
                        && (matches!(request, Request::Prompt(_)) || (create && control.is_some())))
                    || (self.person_prompts
                        && caller.signed_in()
                        && matches!(r.owner, Principal::Agent(_))
                        && matches!(request, Request::Prompt(_)))
                    || (matches!(caller, Principal::Person(_))
                        && matches!(
                            request,
                            Request::Approve(_) | Request::Resume(_) | Request::Stop(_)
                        ))
            })
            .context("unknown session")?;
        // Said before any other reason, and never for what was accepted already.
        if !create {
            self.still_open(session, op)?;
        }
        if matches!(
            request,
            Request::Create(_)
                | Request::Prompt(_)
                | Request::Resume(_)
                | Request::SendNow(_)
                | Request::Approve(_)
        ) {
            ensure!(
                caller.signed_in() || !self.person_only(&reg.provider, Some(&reg.digest)),
                "person required"
            );
            self.check_provider(reg)?;
        }
        self.check_command(reg, request, caller.signed_in() && control.is_none())?;
        ensure!(
            !matches!(request, Request::SendNow(_) | Request::Clear(_))
                || self.offers.queue_control
                || self.db.item(&key(session), &command(op))?.is_some(),
            "not accepted: queue control is not available"
        );
        if let Request::Resume(q) = request
            && q.pause_mark.is_some()
        {
            self.db
                .read_with(|tx| pause_mark::check(tx, session, q.pause_mark.as_deref()))?;
        }
        if let Request::Resume(q) = request
            && caller.signed_in()
            && self.resume_dead(&caller, q)?
        {
            return Ok(Response::Accepted(Accepted {
                tag: AcceptedTag::Accepted,
                stopping: None,
                session: session.into(),
                operation: op.into(),
                start: None,
            }));
        }
        let by = caller.sender();
        // Its text is as long as one of the person for whom both sessions work.
        let author = match &control {
            Some(_) => reg.owner.clone(),
            None => caller.clone(),
        };
        let more = match call.as_ref().and_then(|c| c.long_text(request)) {
            Some(body) => Some(body),
            None => self.prepare_more(&author, request)?,
        };
        let reference = more.as_ref().map(uploads::More::reference).transpose()?;
        let submit =
            |text: &str| json!({"id":op,"text":reference.as_deref().unwrap_or(text),"by":by});
        let mut restart = None;
        let mut order = pausing::Order::default();
        let repeated = self.db.item(&key(session), &command(op))?.is_some();
        let message = match request {
            Request::Create(c) => {
                ensure!(
                    reg.creation == op
                        && reg.provider == c.provider
                        && reg.project() == self.local_project(c),
                    "session already exists"
                );
                // Host-selected start data belongs to the original receipt.
                // A later cold start can select a different provider version.
                let (provider, admission) = if self.db.item(&key(session), &command(op))?.is_some()
                {
                    let original = self.message(session, &command(op))?;
                    (original["provider"].clone(), original["admission"].clone())
                } else {
                    (idle::provider_data(reg), self.admission(session, true))
                };
                let mut body = json!({"tag":"create","session":session,"provider":provider,"admission":admission});
                if let Some(text) = &c.first {
                    body["first"] = submit(text);
                }
                body
            }
            Request::Prompt(c) => {
                let mut body = json!({"tag":"submit","prompt":submit(&c.text)});
                if c.wrap.is_some() && !repeated {
                    ensure!(
                        caller.signed_in()
                            && c.front == Some(true)
                            && c.after_stop.is_none()
                            && self.wrap_target(session, reg)? == c.wrap,
                        wrap::CHANGED
                    );
                    if c.draft.is_some() {
                        self.wraps_waiting(session, None)?;
                    }
                }
                if c.front == Some(true) {
                    ensure!(by == "person" || control.is_some(), "person required");
                    ensure!(
                        self.offers.send_first
                            || self.db.item(&key(session), &command(op))?.is_some(),
                        "not accepted: sending first is not available"
                    );
                    body["front"] = json!(true);
                }
                if c.draft.is_some() {
                    ensure!(by == "person" || control.is_some(), "person required");
                    ensure!(self.offers.drafts || repeated, drafts::OFF);
                }
                if let Some(choice) = &c.after_stop {
                    ensure!(by == "person", "person required");
                    body["after_stop"] = json!(choice);
                }
                ensure!(
                    by == "person"
                        || (c.held.is_none() && c.pause_mark.is_none() && c.own_holds.is_none()),
                    "person required"
                );
                if !repeated {
                    order = self.db.read_with(|tx| pausing::Order::of(tx, session, c))?;
                }
                let start =
                    if notice.is_none() && self.db.item(&key(session), &command(op))?.is_some() {
                        let old = self.message(session, &command(op))?;
                        if let Some(epoch) = old.get("defer") {
                            body["defer"] = epoch.clone();
                        }
                        old.get("start").cloned()
                    } else {
                        self.check_login(session, reg)?;
                        ensure!(
                            !self.db.read_with(|tx| clearing::waits(tx, session))?
                                || self.latest(session)?.1["cursor"]["stopped"] != true,
                            clearing::WAIT
                        );
                        if order.late
                            || self.db.read_with(|tx| {
                                Ok(pausing::mark(tx, session)?.is_some()
                                    || queue_lease::current(tx, session, (self.now)())?.is_some())
                            })?
                        {
                            None
                        } else if notice.is_none()
                            && self.rested(session)?
                            && (caller.signed_in() || self.may_go_on(&caller, session)?)
                        {
                            restart = self.resume_start(session, reg)?.map(|r| r.after(&body));
                            restart.as_ref().map(|r| r.gate().clone())
                        } else if let Some(epoch) =
                            self.db.read_with(|tx| waking::pending(tx, session))?
                        {
                            body["defer"] = json!(epoch);
                            None
                        } else {
                            let start = self.restart_gate(session, reg)?;
                            let open = start
                                .as_ref()
                                .is_some_and(|s| s["admission"]["held"] != true);
                            if !open
                                && notice.is_none()
                                && c.after_stop.is_none()
                                && let Some(epoch) = self.held_epoch(session, reg)?
                            {
                                body["defer"] = json!(epoch);
                                None
                            } else {
                                start
                            }
                        }
                    };
                if let Some(start) = start {
                    body["start"] = start;
                }
                body
            }
            Request::Approve(c) => {
                ensure!(by == "person", "person required");
                // It would wait for a sign-in that does not come back. A stop
                // still reaches the worker. An answer taken before stays taken.
                if self.db.item(&key(session), &command(op))?.is_none() {
                    self.check_answer_login(session, reg)?;
                }
                json!({"tag":"approve","by":by,"epoch":c.epoch,"sequence":c.sequence,"request":c.request,"option":c.option})
            }
            Request::Resume(_) => {
                ensure!(by == "person", "person required");
                let mut body = json!({"tag":"resume","by":by});
                if self.db.item(&key(session), &command(op))?.is_some() {
                    if let Some(start) = self.message(session, &command(op))?.get("start") {
                        body["start"] = start.clone();
                    }
                } else {
                    self.check_login(session, reg)?;
                    restart = self.resume_start(session, reg)?;
                    if let Some(r) = &restart {
                        body["start"] = r.gate().clone();
                    }
                }
                body
            }
            Request::Withdraw(c) => {
                ensure!(
                    c.to_draft != Some(true) || self.offers.drafts || repeated,
                    drafts::OFF
                );
                json!({"tag":"withdraw","by":by,"prompt":c.prompt})
            }
            Request::Replace(c) => json!({"tag":"replace","by":by,"prompt":c.prompt,"text":c.text}),
            Request::Reorder(c) => {
                json!({"tag":"reorder","by":by,"expected":c.expected,"prompts":c.prompts})
            }
            Request::SendNow(c) => {
                if c.wrap.is_some() && !repeated {
                    ensure!(self.wrap_target(session, reg)? == c.wrap, wrap::CHANGED);
                    self.wraps_waiting(session, Some(&c.prompt))?;
                }
                let (body, cold) = self.send_now(reg, c)?;
                restart = cold;
                body
            }
            Request::Clear(c) => json!({"tag":"clear","by":by,"expected":c.expected}),
            Request::Stop(c) => {
                let mut body = json!({"tag":"stop","prompt":c.prompt});
                if c.turn_only == Some(true) {
                    ensure!(
                        caller.signed_in()
                            || self
                                .db
                                .read_with(|tx| calls::asked(tx, &caller, session, &c.prompt))?,
                        "person required"
                    );
                    body["turn_only"] = json!(true);
                }
                body
            }
            _ => bail!("not a command"),
        };
        let initial = if let Request::Create(c) = request {
            let mut initial = self.creation_options(&author, reg, c)?;
            if let Some(call) = call.as_ref() {
                call_presets::apply(
                    call.preset,
                    self.session_options,
                    self.provider_kinds.get(&reg.digest).copied(),
                    &mut initial,
                )?;
            }
            initial
        } else {
            Default::default()
        };
        // A deferred write has a durable NotWritten proof. Re-submit the
        // same prompt under a fresh internal input, retaining one receipt.
        let mut input_id = command(op);
        if notice.is_some() {
            let retired=self.db.read_with(|tx| Ok(tx.query_row(
                "SELECT max(rowid) FROM service_retired WHERE session=? AND item=? AND reason='notice-deferred'",
                (session,&input_id), |r|r.get::<_,Option<u64>>(0))?))?;
            if let Some(row) = retired {
                input_id = format!("command:notice-retry/{row}");
            }
        }
        // A message refuses a wider session instead, see `control::Order`.
        let limited = notice.is_none()
            && control.is_none()
            && matches!(request, Request::Create(_) | Request::Prompt(_));
        let intake = Intake {
            pause_mark: match request {
                Request::Resume(q) => q.pause_mark.clone(),
                _ => None,
            },
            order,
            fingerprint: Some(match &fork {
                Some(order) => delivery::digest(&order.q)?,
                None => delivery::fingerprint(request)?,
            }),
            retry_fence: crate::http::RETRY.try_with(Clone::clone).ok().flatten(),
            wrap: match request {
                Request::SendNow(c) => c.wrap.clone(),
                Request::Prompt(c) if c.draft.is_some() => c.wrap.clone(),
                _ => None,
            },
            creation_title: match request {
                Request::Create(c) => {
                    if let Some(title) = &c.title {
                        ensure!(
                            author.signed_in() && self.offers.rename && manage::readable(title),
                            "not accepted: title unavailable or invalid"
                        );
                    }
                    c.title.clone()
                }
                _ => None,
            },
            sources: match request {
                Request::Create(c) if c.sources.is_some() => {
                    ensure!(
                        author.signed_in() && self.offers.create_context,
                        "not accepted: context unavailable"
                    );
                    c.sources.clone().unwrap_or_default()
                }
                _ => vec![],
            },
            profile: match request {
                Request::Create(c) if c.agent.is_some() => {
                    ensure!(
                        self.agent_profiles && author.signed_in(),
                        "not accepted: agent unavailable"
                    );
                    c.agent.clone()
                }
                _ => None,
            },
            more,
            draft: match request {
                Request::Prompt(c) => c.draft.clone(),
                _ => None,
            },
            answer: match request {
                Request::Approve(c) => c.answer.clone(),
                _ => None,
            },
            call,
            widget: widgets::current(session, op),
            notice,
            control,
            initial,
            limited,
            // A cold start is several decisions, each checked by its own rules.
            edit: (editing && restart.is_none()).then(|| request.clone()),
            restart,
            input: a::Input::Message(a::Message {
                tag: a::MessageTag::Message,
                payload: message.to_string(),
            }),
            registration: reg.clone(),
            caller,
            id: input_id,
            create,
            fork,
            choice: match request {
                Request::Prompt(c) => c.after_stop.clone(),
                _ => None,
            },
            stop: match request {
                Request::Stop(q) => Some(q.prompt.clone()),
                _ => None,
            },
        };
        if !self.repeated(session, &intake)? {
            ensure!(!self.review_exists(session, op)?, "operation conflict");
            if self.paid_api(reg)
                && matches!(
                    request,
                    Request::Create(_) | Request::Prompt(_) | Request::Resume(_)
                )
            {
                // No intake yet. A later failure may still need receipt lookup.
                let gate = (self.gate)(session);
                if !matches!(gate, StartGate::Open) {
                    let reason = match gate {
                        StartGate::Brake => "the crash brake needs a person to review it",
                        StartGate::CrashUntil(_) => "the crash brake is temporarily active",
                        StartGate::LoginPending | StartGate::LoginLost => {
                            "login confirmation is pending"
                        }
                        StartGate::AccountHold => "the account is on hold",
                        StartGate::Spacing => "the account must wait between starts",
                        _ => "the account is unavailable",
                    };
                    anyhow::bail!("not accepted: command not sent because {reason}");
                }
                if matches!(request, Request::Create(c) if c.first.is_some()) {
                    let ready = self.paid_ready.lock().unwrap().clone();
                    ensure!(
                        ready.is_some_and(|check| check(None)),
                        "not accepted: Machine unavailable. Paid first prompt not sent."
                    );
                }
            }
            if !create {
                self.db.read_with(|tx| shelved::open(tx, session))?;
                ensure!(
                    matches!(request, Request::Stop(_)) || !self.blocked(session)?,
                    "session held"
                );
                if !matches!(request, Request::Resume(_)) && !self.blocked(session)? {
                    self.wait_for_input(&key(session)).await?;
                }
                self.check_action(session, request, drawing)?;
            }
            // Only a new command counts. Asking for an old receipt again
            // never opens anything.
            let (reg, id) = (intake.registration.clone(), intake.id.clone());
            self.check_person_send(session, &reg, request)?;
            self.person_sent(session, &reg, request, &id)?;
            let refused = (self.vault
                && matches!(request, Request::Prompt(_))
                && intake.sender().signed_in()
                && intake.draft.is_none()
                && intake.notice.is_none())
            .then(|| self.refused_attempt(session))
            .transpose()?
            .flatten();
            if let Some(traces) = &self.traces
                && matches!(request, Request::Create(_) | Request::Prompt(_))
            {
                traces.queued(session, &id);
            }
            let result = self
                .run_input(session, (self.now)(), None, Some(intake))
                .await;
            if !matches!(&result, Ok(done) if *done != a::Commit::Stale) {
                self.forget_send(session);
            }
            let result = result?;
            ensure!(result != a::Commit::Stale, CHANGED);
            if let Some(attempt) = refused {
                self.requested_after_failure(session, &attempt, op);
            }
            let wrap = match request {
                Request::Prompt(q) => q.wrap.as_ref().map(|target| (&q.operation, target)),
                Request::SendNow(q) => q.wrap.as_ref().map(|target| (&q.prompt, target)),
                _ => None,
            };
            if let Some((prompt, target)) = wrap {
                // Optional and payload-free. The front prompt already has its own receipt.
                let _ = self.wrap_up(session, prompt, target, &reg);
            }
        } else {
            self.check_draft_receipt(request)?;
        }
        Ok(Response::Accepted(Accepted {
            tag: AcceptedTag::Accepted,
            stopping: if matches!(request, Request::Stop(_)) {
                self.told_stopping(session)
            } else {
                None
            },
            session: session.into(),
            operation: op.into(),
            start: if create {
                Some(
                    self.summary(session, reg)
                        .context("committed, receipt unavailable")?
                        .start,
                )
            } else {
                None
            },
        }))
    }
}

// Cover preparation as well as the actor lane. Only the ledger answers
// completed operations, including after restart.
type Active = aside::Mutex<BTreeMap<(String, String), Principal>>;

struct Submission<'a> {
    active: &'a Active,
    key: (String, String),
}

impl Drop for Submission<'_> {
    fn drop(&mut self) {
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key);
    }
}

impl Joined {
    fn entering(
        &self,
        owner: &Principal,
        request: &Request,
    ) -> Result<Option<Submission<'_>>, Problem> {
        let (op, session) = match request {
            Request::Lookup(q) => (&*q.operation, &*q.session),
            _ => match request.key() {
                Some(pair) => pair,
                None => return Ok(None),
            },
        };
        let key = (session.to_owned(), op.to_owned());
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(first) = active.get(&key) {
            if first == owner || matches!(owner, Principal::Person(_)) {
                return Err(problem("operation", crate::http::IN_PROGRESS, ""));
            }
            return Err(problem("operation", "unknown session", ""));
        }
        if matches!(request, Request::Lookup(_)) {
            return Ok(None);
        }
        active.insert(key.clone(), owner.clone());
        Ok(Some(Submission {
            active: &self.active,
            key,
        }))
    }
}

impl Joined {
    /// Whether new texts and files are refused for lack of space. Everything
    /// that ends, answers or takes back work stays possible.
    pub fn with_storage(mut self, full: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.full = Arc::new(full);
        self
    }
}

impl Backend for Joined {
    fn hold_mark(&self, request: &Request) -> Option<String> {
        let (session, op) = match request {
            Request::Pause(q) if q.paused => (&q.session, q.operation.clone()),
            Request::Stop(q) if q.turn_only != Some(true) => {
                (&q.session, format!("request/{}", q.operation))
            }
            _ => return None,
        };
        self.db
            .read_with(|tx| pause_mark::through(tx, session, Some(&op)))
            .ok()
    }

    fn order(&self) -> Option<u64> {
        Some(self.notices.next())
    }

    fn ledger_mark(&self) -> Option<String> {
        self.restore_mark().ok()
    }

    fn close(&self, caller: Caller, q: Close) -> Result<CloseResult, Problem> {
        let Caller::Person { subject } = caller else {
            return Err(problem("operation", "not accepted: person required", ""));
        };
        self.close_number(&Principal::Person(subject), &q)
            .map_err(|err| match err.to_string().as_str() {
                "reserved operation" => {
                    problem("operation", "not accepted: reserved operation", "")
                }
                "person required" | "unknown session" => {
                    problem("operation", "not accepted: person required", "")
                }
                _ => problem("operation", "closure unknown, check the operation", ""),
            })
    }
    fn retry_fence(&self, request: &Request) -> Option<String> {
        let session = match request {
            Request::History(q) => &q.session,
            Request::Lookup(q) => &q.session,
            Request::Prompt(q)
                if q.front.is_none()
                    && q.wrap.is_none()
                    && q.draft.is_none()
                    && q.after_stop.is_none() =>
            {
                &q.session
            }
            _ => return None,
        };
        let service = self.select_account(request).ok()?;
        if !matches!(request, Request::History(_))
            && !resubmit::running(&service.latest(session).ok()?.1)
        {
            return None;
        }
        service.db.read_with(|tx| service.fence(tx, session)).ok()
    }
    async fn execute(&self, caller: Caller, request: Request) -> Result<Response, Problem> {
        request.validate()?;
        let owner = match caller {
            Caller::Person { subject } => Principal::Person(subject),
            Caller::AgentSession { session } => Principal::Agent(session),
        };
        if self.directory_root
            && matches!(owner, Principal::Agent(_))
            && matches!(request, Request::Approve(_) | Request::Resume(_))
        {
            return Err(problem("operation", "not accepted: person required", ""));
        }
        if let Principal::Agent(session) = &owner
            && (Self::is_deleted(&self.db, session).unwrap_or(true)
                || self
                    .find_registration(session)
                    .map_or(true, |r| r.is_some_and(|r| r.owner.automated())))
        {
            return Err(problem("operation", "not accepted: unknown session", ""));
        }
        let _submission = self.entering(&owner, &request)?;
        let outcome = async {
            if let Some(receipt) = self.prior(&owner, &request)? {
                return Ok(receipt);
            }
            // No receipt, and no other copy under way: this refusal is final.
            // A blocked ledger cannot say that, so it answers for itself.
            if matches!(
                request,
                Request::Prompt(_) | Request::Create(_) | Request::Fork(_) | Request::Steer(_)
            ) && (self.full)()
                && !self.db.needs_review()
            {
                bail!(shelved::FULL);
            }
            let service = match self.select_account(&request) {
                // Without its record it has no account, but it can be shown.
                Err(_) if matches!(&request, Request::History(q) if self.unreadable(&q.session)) => {
                    self.clone()
                }
                other => other.context("not accepted: account unavailable or ambiguous")?,
            };
            let result = service.execute_here(owner.clone(), &request).await;
            // An internal writer or a simultaneous close can win during admission.
            if result.is_err()
                && request.key().is_some()
                && let Some(receipt) = self.prior(&owner, &request)?
            {
                return Ok(receipt);
            }
            result
        }
        .await;
        outcome.map_err(|err| Self::command_problem(&request, err))
    }
}
impl Joined {
    async fn execute_here(&self, owner: Principal, request: &Request) -> Result<Response> {
        if let Request::Withdraw(q) = request
            && let Some(id) = q.prompt.strip_prefix("notice:")
        {
            match self.withdraw_owed(&owner, q, id) {
                Ok(Some(receipt)) => Ok(receipt),
                Ok(None) => self.accept(owner, request).await,
                Err(e) => Err(e),
            }
        } else if let Request::ClearConversation(q) = request {
            self.clear_conversation(&owner, q, None)
        } else if let Request::SaveDraft(q) = request {
            self.save_draft(&owner, q, request, None)
        } else if let Request::DropDraft(q) = request {
            self.drop_draft(&owner, q, None)
        } else if let Request::Pause(q) = request {
            self.pause(&owner, q).await
        } else if let Request::Trash(q) = request {
            self.trash(&owner, q)
        } else if let Request::Restore(q) = request {
            self.restore(&owner, q)
        } else if let Request::RestoreShown(q) = request {
            self.restore_shown(&owner, q)
        } else if let Request::Mute(q) = request {
            self.mute(&owner, q)
        } else if let Request::Fork(q) = request {
            self.fork(owner, q).await
        } else if let Request::Hibernate(q) = request {
            self.hibernate(&owner, q)
        } else if let Request::Info(q) = request {
            self.info(&owner, q)
        } else if let Request::Rename(q) = request {
            self.rename(&owner, q)
        } else if let Request::SetOption(q) = request {
            self.store_option(&owner, q)
        } else if let Request::Steer(q) = request {
            self.steer(&owner, q)
        } else if let Request::EndAnyway(q) = request {
            self.end_anyway(&owner, q).await
        } else if let Request::EndWorker(q) = request {
            self.end_worker(&owner, q)
        } else if let Request::Dismiss(q) = request {
            self.dismiss(&owner, q)
        } else if let Request::Reevaluate(q) = request {
            self.reevaluate(&owner, q).await
        } else if request.key().is_some() {
            self.accept(owner, request).await
        } else if let Request::ListSessions(_) = request {
            // Many short reads, one page after the other. Not on the thread
            // that carries every other answer and the notices.
            let (service, request) = (self.clone(), request.clone());
            let recent = crate::http::RECENT
                .try_with(Clone::clone)
                .unwrap_or_default();
            // Only these have places of their own (`transfers`). Any other list
            // holds one that a send may need, and waits for nobody.
            let place = match &recent {
                Some(_) => Some(LISTS.acquire().await?),
                None => None,
            };
            tasks::blocking(timings::carry_call(move || {
                let _place = place;
                crate::http::RECENT.sync_scope(recent, || service.read(&owner, &request))
            }))
            .await?
        } else {
            self.read(&owner, request)
        }
    }
    /// See `order::Notices::next`.
    pub(crate) fn began(&self) -> u64 {
        self.notices.next()
    }
    fn command_problem(request: &Request, err: anyhow::Error) -> Problem {
        let reason = err.to_string();
        let reason = reason
            .strip_prefix("not accepted: ")
            .unwrap_or(match reason.as_str() {
                "person required"
                | "worker not resolved"
                | "no matching worker"
                | "session held"
                | "wrong held input"
                | "unknown session"
                | "operation closed"
                | "operation conflict"
                | "stale approval"
                | "not running"
                | "never accepted"
                | "unknown attempt"
                | "session already exists"
                | "invalid session"
                | "unavailable provider" => &reason,
                _ => "unavailable, inspect history before acting",
            });
        let rule = if matches!(reason, "operation conflict" | "operation closed")
            || request.key().is_none()
        {
            reason.to_owned()
        } else if reason.starts_with("unavailable,") {
            crate::http::note_failure(&err);
            "outcome unknown, look up the same operation ID before acting".into()
        } else {
            format!("not accepted: {reason}")
        };
        problem("operation", &rule.chars().take(256).collect::<String>(), "")
    }
}

#[cfg(test)]
#[tasks::test]
async fn a_command_waits_for_every_due_input() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    let input = serde_json::to_vec(&json!({"tag":"timer","timer_id":"t","payload":"start"}))?;
    let raw = rusqlite::Connection::open(dir.path().join("db/ledger.sqlite"))?;
    for id in ["first", "second"] {
        raw.execute(
            "INSERT INTO deliveries(recipient,input_id,due_at_ms,payload) VALUES('session/n-a',?,0,?)",
            (id, &input),
        )?;
    }
    let service = Arc::new(Joined::new(db, Arc::default(), "one".into()).hosted("one"));
    // Like the dispatcher: a pass takes one input, then only a wake starts the next.
    let dispatcher = tasks::spawn({
        let service = service.clone();
        async move {
            loop {
                service.dispatch.notified().await;
                raw.execute(
                    "UPDATE deliveries SET parked=1 WHERE id=(SELECT MIN(id) FROM deliveries WHERE parked=0)",
                    [],
                )?;
                service.recovered();
            }
            #[allow(unreachable_code)]
            Ok::<_, anyhow::Error>(())
        }
    });
    let waited = service.wait_for_input("session/n-a").await;
    dispatcher.abort();
    waited
}

/// Only the dispatcher takes a due input. Before, each notice that it still
/// owed waited a second for the dispatcher itself, and every session with it.
#[tokio::test(start_paused = true)]
async fn the_dispatcher_never_waits_for_itself() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    let input = serde_json::to_vec(&json!({"tag":"timer","timer_id":"t","payload":"start"}))?;
    rusqlite::Connection::open(dir.path().join("db/ledger.sqlite"))?.execute(
        "INSERT INTO deliveries(recipient,input_id,due_at_ms,payload) VALUES('session/n-a','t',0,?)",
        [&input],
    )?;
    let service = Joined::new(db, Arc::default(), "one".into()).hosted("one");
    let began = clock::Instant::now();
    wait::IN_PASS
        .scope((), async {
            for _ in 0..30 {
                let refused = service.wait_for_input("session/n-a").await.unwrap_err();
                assert_eq!(refused.to_string(), BUSY);
            }
            assert!(service.wait_for_input("session/n-b").await.is_ok());
        })
        .await;
    assert_eq!(began.elapsed(), std::time::Duration::ZERO);
    Ok(())
}

#[cfg(test)]
#[tasks::test]
async fn relay_response_wakes_the_registered_account() -> Result<()> {
    use machine_link::{Execution, Line};
    use machine_wire::execution::{Control, Event, Frame, Response, RuntimeLocation};
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    db.write_with(|tx|{
        let reg=json!({"scope":"second","owner":{"Agent":"creator"},"provider":"codex","digest":"codex","creation":"setup"});
        tx.execute("INSERT INTO service_sessions VALUES('n-test',?)",[serde_json::to_vec(&reg)?])?;
        Ok(())
    })?;
    let target = crate::execution::Target {
        service: "service".into(),
        worker: "node".into(),
        code: "code".into(),
        workspace: "project".into(),
        source_path: "/project".into(),
        executor_digest: format!("sha256:{}", "a".repeat(64)),
        worker_service: None,
    };
    let mut shared = None;
    let mut account = |scope: &str| {
        Joined::new(db.clone(), Arc::default(), scope.into())
            .hosted("first")
            .attach_execution(&target, "node", "codex", &mut shared)
    };
    let first = account("first")?;
    let second = account("second")?;
    let router = shared.unwrap();
    let line = |m: &str| Line {
        machine: m.into(),
        generation: 1,
    };
    let (tx, _rx) = tasks::Signal::pair();
    router.online(line("node"), tx.clone()).unwrap();
    router.online(line("code"), tx).unwrap();
    let mut launch = machine_wire::StartSession {
        session_id: "n-test".into(),
        provider: "codex".into(),
        ..Default::default()
    };
    assert!(router.place("node", &mut launch).is_err());
    let mut id = None;
    router
        .flush(&line("node"), &mut |text| {
            let Frame::Command {
                command: Control::Execution { request_id, .. },
            } = serde_json::from_str(text).unwrap()
            else {
                panic!()
            };
            id = Some(request_id);
            Ok(())
        })
        .unwrap();
    let wake = |service: &Joined| {
        clock::timeout(
            std::time::Duration::from_millis(10),
            service.dispatch.clone().notified_owned(),
        )
    };
    let _ = wake(&first).await;
    let _ = wake(&second).await;
    router
        .accept(
            &line("node"),
            Frame::Event {
                event: Event::ExecutionResponse {
                    request_id: id.unwrap(),
                    response: Box::new(Response::RuntimePrepared {
                        runtime: RuntimeLocation {
                            machine_id: "node".into(),
                            cwd: "/runtime".into(),
                        },
                    }),
                },
            },
        )
        .unwrap();
    assert!(wake(&second).await.is_ok(), "no wake for session owner");
    assert!(wake(&first).await.is_err(), "unrelated account was woken");
    Ok(())
}
