//! A service scope has one native placement. No implicit account or handover.
#[path = "account.rs"]
mod admin;
mod agent_use;
mod agents;
mod dashboard;
pub(super) use dashboard::quotas::Quotas;
pub(super) mod layout;
#[path = "login.rs"]
pub(crate) mod login;
#[path = "protected.rs"]
mod protected;
mod ui_history;
use super::everyday::Everyday;
use super::{Config, machine::Machines, now};
use crate::join::{self, Joined, MachineJournal, MachineRoute, StartGate};
use account_authority::{self as ac, Clock};
use anyhow::{Result, ensure};
use clock::Instant;
use ledger::Journal;
use machine_link::{Action, Admission, Error, Gate, Request, Session};
use machine_wire::StartSession;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;

#[derive(serde::Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Account {
    policy: ac::Policy,
    plugin: ac::Extra,
    pub(super) place: ac::Place,
    provider_directory: std::path::PathBuf,
    service_signer: Option<std::path::PathBuf>,
    provider_policy: std::path::PathBuf,
    auth_contract_fingerprint: String,
    #[serde(skip)]
    everyday: Everyday,
    #[serde(skip)]
    native: Option<Arc<login::Login>>,
    admitted: bool,
    /// One sign-in serves several Machines: the scope of the place where a
    /// person signs in, on every place of the account, itself included.
    #[serde(default)]
    pub(super) one_sign_in: Option<String>,
    /// The one handover this operator approval is for.
    claude_handover: Option<u64>,
    /// Operator declaration for a new, independently owned subscription.
    #[serde(default)]
    fresh_subscription: bool,
    provider: String,
    provider_account_id: machine_wire::ProviderAccountId,
    provider_version: String,
    provider_generation_digest: String,
    generation: String,
    cwd: String,
}
// Preserve the stop obligation across restarts, including workers whose
// first authenticated snapshot arrives after the refusal.
pub(super) const END_WORKERS: &str = "end_account_workers";
impl Account {
    pub(super) fn fresh(&self) -> bool {
        self.fresh_subscription
            && protected::admits(&self.provider)
            && self.claude_handover.is_none()
            && self.one_sign_in.is_none()
            && self.service_signer.is_none()
    }
    pub(super) fn public_state(&self) -> (&str, bool) {
        (&self.provider, self.admitted)
    }
    pub(super) fn uses_relay(&self, target: &crate::execution::Target) -> bool {
        target.routes(&self.place.machine, &self.provider)
    }
    pub(super) fn place(&self) -> &ac::Place {
        &self.place
    }
    /// This scope is a further place of the account that another one names.
    pub(super) fn another_place(&self, scope: &str) -> bool {
        self.one_sign_in
            .as_deref()
            .is_some_and(|name| name != scope)
    }
    /// Whether `scope` is this account or one of its further places.
    pub(super) fn part_of(&self, scope: &str, account: &str) -> bool {
        scope == account || self.one_sign_in.as_deref() == Some(account)
    }
    /// The login of the authority is the one that this place works with. Where
    /// one sign-in serves several Machines it may be an earlier one.
    fn holds_login(&self, login: &ac::SignedIn) -> bool {
        let shared = self.native.as_ref().is_some_and(|l| l.shared().is_some());
        login.usable
            && self.generation().is_some_and(|current| {
                login.generation == current || (shared && login.generation < current)
            })
    }
    /// The Claude policy has to equal its reviewed file.
    fn extras(&self) -> Vec<ac::Extra> {
        let own = !protected::covers(&self.provider) || self.gateway_account();
        own.then(|| self.everyday.account()).into_iter().collect()
    }
    /// The policy that the authority applies now.
    fn current(&self) -> ac::Policy {
        self.extras()
            .iter()
            .fold(self.policy.clone(), |policy, extra| policy.with(extra))
    }
    pub(super) fn browser_id(&self) -> &machine_wire::ProviderAccountId {
        &self.provider_account_id
    }
    pub(super) fn uuid(&self) -> &str {
        self.provider_account_id.as_str()
    }
    fn effective(&self) -> Result<ac::Policy> {
        // Check the host setting before a plugin can mask an unsafe default.
        ensure!(
            !provider_signals::claude::matches(&self.provider) || self.policy.unlisted_signal_holds,
            "Claude requires unlisted_signal_holds"
        );
        let policy = join::account_policy(
            self.policy.clone(),
            &self.plugin,
            Some(join::PrivatePlacement {
                places: self.policy.places.clone(),
                own_login_allowed: self.policy.own_login_allowed || self.fresh(),
            }),
        )
        .map_err(anyhow::Error::msg)?;
        let rule = ac::SignalRule {
            reason: END_WORKERS.into(),
            lift: ac::Lift::Person,
            least_ms: 0,
            untold_ms: 0,
            by_group: false,
        };
        let policy = policy.with(&ac::Extra {
            signals: [
                ("suspended".into(), rule.clone()),
                ("policy_violation".into(), rule),
            ]
            .into(),
            ..Default::default()
        });
        ensure!(policy.unlisted_signal_holds, "unlisted signals must hold");
        policy.check().map_err(anyhow::Error::msg)?;
        if matches!(
            self.provider.as_str(),
            "matrix-pi-openai" | "matrix-pi-anthropic" | "matrix-pi-deepseek"
        ) {
            ensure!(
                ((self.provider != "matrix-pi-anthropic" && self.one_sign_in.is_some())
                    || (policy.limits.turns_at_once <= 1 && policy.limits.sessions_at_once <= 1))
                    && policy.limits.starts_per_hour <= 6
                    && policy.alone.restarts == 0
                    && policy.alone.account.full == 0
                    && policy.aside.per_hour == 0
                    && policy
                        .signals
                        .values()
                        .flatten()
                        .all(|rule| rule.lift == ac::Lift::Person),
                "paid account limits required"
            );
        }
        Ok(policy)
    }
    pub fn validate(&self, cfg: &Config) -> Result<()> {
        ensure!(
            !self.fresh_subscription || self.fresh(),
            "invalid fresh subscription"
        );
        if self.provider == "claude-deepseek" {
            ensure!(
                self.one_sign_in.is_some()
                    && self.claude_handover.is_none()
                    && cfg.shared_provider_machines.contains(&self.place.machine),
                "DeepSeek requires a dedicated key placement"
            );
        } else if machine_link::vendor(&self.provider) == Some(machine_link::Vendor::Anthropic) {
            ensure!(
                super::config::anthropic_machine(&cfg.floors)? == Some(self.place.machine.as_str()),
                "Anthropic Machine mismatch"
            );
            ensure!(
                self.fresh() || !self.admitted || self.claude_handover.is_some_and(|n| n > 0),
                "missing approved handover"
            );
            protected::policy(&self.policy, self.fresh())?;
            ensure!(
                cfg.is_head(&self.place.machine)
                    || cfg.execution.as_ref().is_some_and(|t| self.uses_relay(t)),
                "Execution route required"
            );
        }
        ensure!(
            cfg.execution
                .as_ref()
                .is_none_or(|t| t.code != self.place.machine)
                && cfg.machines.contains_key(&self.place.machine)
                && self.effective()?.places.contains(&self.place)
                && !self.provider_account_id.is_default()
                && (matches!(
                    self.provider.as_str(),
                    "matrix-pi-openai"
                        | "codex-deepseek"
                        | "deepseek-harness"
                        | "matrix-pi-deepseek"
                        | "claude-deepseek"
                        | "grok"
                        | "codex"
                        | "antigravity"
                ) || protected::admits(&self.provider))
                && self.provider_directory.is_absolute()
                && self.provider_policy.is_absolute()
                && !self.auth_contract_fingerprint.trim().is_empty()
                && !self.provider.trim().is_empty()
                && !self.provider_version.trim().is_empty()
                && !self.provider_generation_digest.trim().is_empty()
                && !self.generation.trim().is_empty()
                && std::path::Path::new(&self.cwd).is_absolute(),
            "invalid account placement"
        );
        Ok(())
    }
    /// Only Antigravity has more than one usage group.
    fn groups(&self, db: &Journal, session: &str) -> Option<std::collections::BTreeSet<String>> {
        if self.provider != "antigravity" {
            return None;
        }
        join::models::session_group(db, session).map(|group| [group.into()].into())
    }
    fn paid_ready(&self) -> bool {
        self.admitted
            && self
                .native
                .as_ref()
                .is_some_and(|login| login.installed() && login.current().is_some())
    }
    fn generation(&self) -> Option<u64> {
        self.native.as_ref()?.current()
    }
    fn gateway_account(&self) -> bool {
        self.provider == "claude-deepseek"
            && self.one_sign_in.is_some()
            && self.claude_handover.is_none()
            && self.native.as_ref().is_some_and(|l| l.shared().is_some())
    }
    fn gateway_launch(
        &self,
        machine: &str,
        launch: &StartSession,
        retained: impl FnOnce() -> bool,
    ) -> bool {
        self.gateway_account()
            && self.provider == launch.provider
            && self.place.machine == machine
            && self.provider_account_id == launch.provider_account_id
            && ((self.provider_version == launch.provider_version
                && self.provider_generation_digest == launch.provider_generation_digest)
                || retained())
            && launch
                .provider_auth_generation
                .is_some_and(|g| g > 0 && self.generation().is_some_and(|current| g <= current))
    }
    fn binding(&self, scope: &str, r: &Request) -> Session {
        Session {
            account: scope.into(),
            epoch: r.attempt.epoch,
            worker: None,
            launch: StartSession {
                session_id: r.attempt.session.clone(),
                provider: self.provider.clone(),
                provider_account_id: self.provider_account_id.clone(),
                provider_version: self.provider_version.clone(),
                provider_generation_digest: self.provider_generation_digest.clone(),
                generation: self.generation.clone(),
                provider_auth_generation: self.generation(),
                // Gateway workers report an explicit off policy even when
                // omitted. Pin it at launch so snapshot equality stays exact.
                cache_protection: matches!(
                    self.provider.as_str(),
                    "codex-deepseek"
                        | "deepseek-harness"
                        | "matrix-pi-deepseek"
                        | "claude-deepseek"
                )
                .then_some(false),
                cwd: self.cwd.clone(),
                ..Default::default()
            },
        }
    }
}
#[derive(Clone)]
pub(super) struct Time {
    boot: Option<String>,
    up: u64,
    start: Instant,
}
impl Time {
    fn new() -> Self {
        let up = std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok());
        let boot = up
            .and_then(|_| std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok())
            .map(|s| s.trim().to_owned());
        Self {
            boot,
            up: (up.unwrap_or_default() * 1000.) as u64,
            start: Instant::now(),
        }
    }
}
impl Clock for Time {
    fn now(&self) -> ac::Now {
        ac::Now {
            boot: self.boot.clone(),
            up_ms: self.up + self.start.elapsed().as_millis() as u64,
            day_ms: now(),
        }
    }
}
#[derive(Clone)]
pub(super) struct Guard {
    stop: watch::Receiver<bool>,
}
impl Gate for Guard {
    fn valid(&self) -> bool {
        !*self.stop.borrow()
    }
}
type Authority = ac::Authority<Journal, Time>;
#[path = "placed.rs"]
mod placed;
pub(super) type Adapter = placed::Placed;
#[derive(Clone)]
pub(super) struct Route {
    announced: Arc<AtomicU32>,
    pub(super) machine: String,
    scope: String,
    service: Joined,
    guard: Guard,
    time: Time,
    account: Option<Arc<Account>>,
    authority: Arc<Authority>,
    /// The services of all places of this account, where it has several.
    places: Arc<std::sync::OnceLock<Vec<Joined>>>,
}
impl Route {
    pub(super) fn subscription_id(&self) -> Option<&machine_wire::ProviderAccountId> {
        self.account
            .as_ref()
            .filter(|a| a.fresh())
            .map(|a| a.browser_id())
    }
    pub(super) fn current_login(&self) -> Option<std::sync::Weak<login::Login>> {
        self.account.as_ref()?.native.as_ref().map(Arc::downgrade)
    }
    pub(super) fn active_sessions(&self) -> Result<usize> {
        Ok(dashboard::holders(self)?.len())
    }
    fn groups(&self, a: &Account, session: &str) -> Option<std::collections::BTreeSet<String>> {
        a.groups(self.service.journal(), session)
    }
    pub(super) fn login(&self) -> Option<&login::Login> {
        self.account.as_ref()?.native.as_deref()
    }
    /// Only where one sign-in serves several Machines.
    fn first_login(&self) -> Option<u64> {
        let login = signed_in(self.account.as_ref()?, &self.authority, &self.scope)?;
        self.login()?.first(login)
    }
    pub fn journal(&self) -> MachineJournal<Route> {
        MachineJournal::new(self.service.clone(), self.clone(), self.authority.clone())
    }
    pub(super) fn announce(&self, maximum: u32) {
        self.announced.store(maximum, Ordering::Release);
    }
    pub(super) fn workspaces(&self, roots: &[machine_wire::MachineWorkspace]) {
        if let Some(a) = &self.account {
            self.service.advertise(&a.cwd, roots);
        }
    }
    pub(super) fn clear_line(&self) {
        self.service.disconnected();
    }
    pub fn wake(&self) {
        self.service.wake_dispatch();
        // What ended here may be what another place waited for.
        for service in self.places.get().into_iter().flatten() {
            service.wake_dispatch();
        }
    }
}
impl MachineRoute for Route {
    type Time = Time;
    type Guard = Guard;
    fn machine(&self) -> &str {
        &self.machine
    }
    fn policy(&self) -> Option<(ac::Policy, ac::Now)> {
        Some((self.account.as_ref()?.current(), self.time.now()))
    }
    fn start_policy(&self, state: &ac::State, policy: &mut ac::Policy) {
        if let Some(a) = &self.account {
            localize(a, state, &self.announced, policy);
        }
    }
    fn guard(&self, r: &Request) -> Result<Guard, Error> {
        let a = self.account.as_ref().ok_or(Error::Account)?;
        if matches!(r.action, Action::StopSession)
            || !self.guard.valid()
            || self.service.provider_id(&r.attempt.session).as_ref().ok() != Some(&a.provider)
        {
            return Err(Error::Busy);
        }
        // The link serializes controls with signal handling. Starts and prompts
        // also pass the authority's last check at the writer.
        if !matches!(r.action, Action::Cancel | Action::Hibernate)
            && (!a.admitted || {
                let state = self
                    .authority
                    .state(&self.scope)
                    .map_err(|_| Error::Account)?;
                state
                    .hold_for(self.groups(a, &r.attempt.session).as_ref())
                    .is_some()
                    || !protected::moved(a, &state)
            })
            && !self.service.is_denial(r).unwrap_or(false)
        {
            return Err(Error::Busy);
        }
        if matches!(r.action, Action::Prompt(_))
            && self
                .login()
                .is_some_and(|l| !l.may_prompt(&r.attempt.attempt_id))
        {
            return Err(Error::Busy);
        }
        Ok(self.guard.clone())
    }
    fn admission(&self, r: &Request) -> Result<Admission, Error> {
        let a = self.account.as_ref().ok_or(Error::Account)?;
        let ticket = self
            .service
            .reservation_for(r)
            .map_err(|_| Error::Storage)?
            .filter(|t| t.request() == r)
            .ok_or(Error::Unclaimed)?;
        if matches!(
            a.provider.as_str(),
            "matrix-pi-openai" | "matrix-pi-anthropic" | "matrix-pi-deepseek" | "claude-deepseek"
        ) && (!matches!(ticket.by(), ac::By::Person) || !a.paid_ready())
        {
            return Err(Error::Account);
        }
        if protected::covers(&a.provider) && !a.fresh() && ticket.by() != ac::By::Person {
            return Err(Error::Busy);
        }
        Ok(Admission {
            account: self.scope.clone(),
            provider: a.provider.clone(),
            provider_account_id: a.provider_account_id.clone(),
            place: a.place.clone(),
            login: signed_in(a, &self.authority, &self.scope)
                .or(a.generation())
                .ok_or(Error::Account)?,
            first: self
                .service
                .first_for(
                    &r.attempt.session,
                    self.first_login()
                        .or(a.generation())
                        .ok_or(Error::Account)?,
                )
                .map_err(|_| Error::Storage)?,
            credential: a.generation().ok_or(Error::Account)?,
            by: ticket.by(),
            groups: self.groups(a, &r.attempt.session),
            write_ms: a.policy.write_ms,
        })
    }
    fn credential_refused(&self) {
        if let Some(login) = self.login() {
            eprintln!(
                "The provider refused the credential of one session on {}",
                self.machine
            );
            login.session_refused();
        }
    }
    fn stop_workers(&self, account: &str) {
        if account != self.scope {
            return;
        }
        // This runs under the link lock. The dispatcher owns the actual writes.
        // The authority stores the hold. A second latch would survive its release.
        self.wake();
    }
}

/// The login that the authority holds for the place of one sign-in.
fn signed_in(a: &Account, authority: &Authority, scope: &str) -> Option<u64> {
    a.native.as_ref()?.shared()?;
    let state = authority.state(scope).ok()?;
    let login = state.logins.get(&a.place.machine)?;
    a.holds_login(login).then_some(login.generation)
}

/// Every place of an account names the same account in the same words. Only
/// its Machine, its scope and what a session finds there differ.
pub(super) fn one_sign_in(cfg: &Config) -> Result<()> {
    let accounts: std::collections::BTreeMap<&str, &Account> = cfg
        .account
        .iter()
        .map(|a| (cfg.scope.as_str(), a))
        .chain(cfg.accounts.iter().map(|(scope, a)| (scope.as_str(), a)))
        .collect();
    let mut machines = std::collections::BTreeSet::new();
    for (scope, a) in &accounts {
        let Some(name) = &a.one_sign_in else {
            continue;
        };
        let first = accounts.get(name.as_str()).copied();
        ensure!(
            cfg.account_vault.as_ref().is_some_and(|p| p.is_absolute())
                && (a.provider == "codex"
                    || (a.provider == "antigravity"
                        && cfg.shared_provider_machines.contains(&a.place.machine)
                        && cfg.floors.contains_key(&a.place.machine))
                    || (matches!(
                        a.provider.as_str(),
                        "grok"
                            | "matrix-pi-openai"
                            | "codex-deepseek"
                            | "deepseek-harness"
                            | "matrix-pi-deepseek"
                            | "claude-deepseek"
                    ) && cfg.shared_provider_machines.contains(&a.place.machine)))
                && a.service_signer.is_some()
                && machines.insert((name, &a.place.machine))
                && first.is_some_and(|first| {
                    first.one_sign_in.as_ref() == Some(name)
                        && first.provider == a.provider
                        && first.provider_account_id == a.provider_account_id
                        && first.provider_version == a.provider_version
                        && first.provider_generation_digest == a.provider_generation_digest
                        && first.auth_contract_fingerprint == a.auth_contract_fingerprint
                        && first.service_signer == a.service_signer
                        && first.policy == a.policy
                        && first.plugin == a.plugin
                        && first.admitted == a.admitted
                }),
            "invalid account with one sign-in: {scope}"
        );
    }
    Ok(())
}

/// Before the account with this scope may leave the configuration: its
/// credential is gone here and on every Machine that had it. A service without
/// the account has no sign-out for it and delivers no wipe.
pub fn check_signed_out(cfg: &Config, scope: &str, machine: Option<&str>) -> Result<()> {
    use account_vault::Remains;
    use anyhow::Context as _;
    let account = (cfg.accounts.get(scope))
        .or(cfg.account.as_ref().filter(|_| cfg.scope == scope))
        .filter(|a| a.one_sign_in.as_deref() == Some(scope))
        .context("no account with one sign-in has this scope")?;
    let vault = cfg.account_vault.as_ref().context("no account vault")?;
    let (id, provider) = (&account.provider_account_id, &account.provider);
    if let Some(machine) = machine {
        anyhow::ensure!(
            !account_vault::held_by(vault, id, provider, machine)?,
            "Machine {machine} did not confirm yet that the credential of account {scope} is gone"
        );
        return Ok(());
    }
    match account_vault::remains(vault, id, provider)? {
        Remains::Nothing => Ok(()),
        Remains::SignedIn => anyhow::bail!(
            "account {scope} is still signed in. Sign out in Settings first and wait for its Machines"
        ),
        Remains::Machines(waiting) => anyhow::bail!(
            "account {scope} is signed out, but these Machines did not confirm yet that the credential is gone: {}",
            waiting.join(", ")
        ),
    }
}

fn choices(
    pins: &super::extension::Catalog,
    cfg: &Config,
    db: Journal,
    routes: &std::collections::BTreeMap<String, Route>,
    translation: bool,
) -> axum::Router {
    use axum::{Extension, http::StatusCode, routing::get};
    use serde_json::json;
    let projects: Vec<_> = cfg
        .projects
        .iter()
        .map(|p| (&p.name, &p.machine))
        .chain(cfg.execution.iter().map(|t| (&t.workspace, &t.worker)))
        .map(|(name, machine)| json!({"name":name,"machine":machine}))
        .collect();
    let mut portable = Vec::new();
    let browsers = !db.needs_review();
    let mut further = Vec::new();
    let accounts: Vec<_> = routes
        .values()
        .filter_map(|r| {
            let a = r.account.as_ref()?;
            let mut row = json!({"scope":r.scope,"provider":a.provider,"machine":r.machine});
            // Its projects are on these Machines, never on its own.
            if let Some(head) = cfg.heads.get(&r.machine) {
                row["hands"] = json!(head.hands.keys().collect::<Vec<_>>());
            }
            if a.another_place(&r.scope) {
                row["account"] = json!(a.one_sign_in);
                further.extend(a.native.clone().map(|login| (r.scope.clone(), login)));
            }
            if cfg.offers().session_login {
                row["version"] = json!(a.provider_version);
                row["digest"] = json!(a.provider_generation_digest);
            }
            if browsers && cfg.machine_browsers.contains_key(&r.scope) {
                row["machine_browser"] = json!(true);
            }
            if a.fresh() {
                row["fresh_subscription"] = json!(true);
            }
            if cfg.access_modes
                && let Some(modes) = crate::join::modes::offer(&a.provider)
            {
                row["access_modes"] = modes;
            }
            if let Some(login) = a.native.as_ref().filter(|l| l.portable()) {
                portable.push((
                    r.scope.clone(),
                    login.clone(),
                    !matches!(
                        a.provider.as_str(),
                        "matrix-pi-openai" | "matrix-pi-deepseek" | "claude-deepseek"
                    ) || a.admitted,
                    (a.provider == "matrix-pi-openai").then(|| r.service.clone()),
                ));
            }
            Some(row)
        })
        .collect();
    let mut list = json!({"projects":projects,"accounts":accounts});
    if browsers && !cfg.machine_browsers.is_empty() {
        list["machine_browser_index"] = json!(true);
    }
    if browsers && super::browser::left_behind(cfg) {
        list["machine_browser_left"] = json!(true);
    }
    if !cfg.display_names.is_empty() {
        list["display_names"] = json!(cfg.display_names);
    }
    if let Some(bounds) = &cfg.link {
        list["link_v2"] = json!(super::link::table(bounds));
    }
    if let Some(reason) = pins.reason {
        list["extension_management_reason"] = json!(reason);
    } else if pins.available() && !db.needs_review() {
        list["settings_extension_management"] = json!(true);
    }
    if cfg.settings_sign_out_all {
        list["settings_sign_out_all"] = json!(true);
    }
    if cfg.settings_upgrades {
        list["settings_upgrades"] = json!(true);
    }
    if cfg.settings_maintenance {
        list["settings_maintenance"] = json!(true);
    }
    if cfg.push.is_some() && !db.needs_review() {
        list["notification_presence"] = json!(true);
    }
    if cfg.settings_observability {
        list["settings_observability"] = json!(true);
        list["ui_history"] = json!(true);
    }
    if cfg.timings.is_some() {
        list["timings"] = json!(true);
        // This service also takes faults, smoothness and the purpose of a read.
        list["timings_more"] = json!(true);
    }
    if cfg.settings_evals {
        list["settings_evals"] = json!(true);
    }
    if cfg.settings_security {
        list["settings_security"] = json!(true);
    }
    if cfg.settings_experiments {
        list["settings_experiments"] = json!(true);
    }
    let routing = cfg.review_routing;
    let agent_profiles = cfg.agent_profiles && !db.needs_review();
    let agent_settings = agents::settings(cfg, routes);
    if agent_use::enabled(cfg, &db) {
        list["settings_agent_use"] = json!(true);
    }
    let standing = cfg.memory_defaults();
    let live = cfg.everyday.clone();
    if cfg.tools_enabled() {
        list["session_tools"] = json!(true);
        if cfg.session_tiers {
            list["session_tiers"] = json!(true);
        }
        if cfg.session_memory {
            list["session_memory"] = json!(true);
        }
    }
    if translation {
        list["settings_translation"] = json!(true);
    }
    if super::skills::enabled(cfg) {
        list["settings_integration"] = json!(true);
    }
    if cfg.settings_about {
        if cfg.settings_layout {
            list["settings_layout"] = json!(true);
        }
        list["settings_about"] = json!(true);
    }
    if cfg.settings_capacity {
        list["settings_capacity"] = json!(true);
    }
    if cfg.settings_machines {
        list["settings_machines"] = json!(true);
    }
    if cfg.offers().session_login {
        list["session_login"] = json!(true);
    }
    if cfg.settings_providers {
        list["settings_providers"] = json!(true);
    }
    if cfg.settings_usage {
        list["settings_usage"] = json!(true);
        if cfg.settings_quota {
            list["settings_quota"] = json!(true);
            list["settings_limits"] = json!(true);
            if cfg.settings_reset && !db.needs_review() {
                list["settings_reset"] = json!(true);
            }
        }
    }
    if cfg.message_document {
        list["message_document"] = json!(true);
    }
    if cfg.conversation_pages {
        list["conversation_pages"] = json!(true);
    }
    if cfg.conversation_branches {
        list["conversation_branches"] = json!(true);
    }
    if cfg.work_tabs {
        list["work_tabs"] = json!(true);
    }
    if cfg.documents && cfg.message_pins {
        list["documents"] = json!(true);
    }
    if cfg.call_stop
        && cfg.call_view
        && cfg
            .agent_calls
            .is_some_and(|p| p.mode != super::calls::Mode::List)
    {
        list["call_stop"] = json!(true);
    }
    list["delegated"] = json!(true);
    // An answer may name the place of the question that the person saw.
    list["answer_position"] = json!(true);
    if cfg.call_clear && cfg.call_view {
        list["call_clear"] = json!(true);
    }
    if cfg.message_pins {
        list["message_pins"] = json!(true);
    }
    if cfg.side_questions {
        list["side_questions"] = json!(true);
    }
    if cfg.worker_subagents {
        list["worker_subagents"] = json!(true);
    }
    if cfg.activity {
        list["activity"] = json!(true);
    }
    if super::reviews::enabled(cfg) {
        list["reviews"] = json!(true);
    }
    if cfg.uploads {
        list["uploads"] = json!(true);
    }
    if cfg.session_options {
        list["session_options"] = json!(true);
    }
    if cfg.session_info {
        list["info"] = json!(true);
    }
    if cfg.session_reload {
        list["session_reload"] = json!(true);
        if cfg.session_provider_update {
            list["session_provider_update"] = json!(true);
            if cfg.automatic_updates {
                list["automatic_updates"] = json!(true);
            }
        }
    }
    if cfg.steer && cfg.delivery_steer {
        list["delivery_steer"] = json!(true);
    }
    if cfg.steer && cfg.delivery_steer && cfg.checkpoint {
        list["checkpoint"] = json!(true);
    }
    if cfg.fork && cfg.fork_target && cfg.create_context && cfg.session_options {
        list["fork_target"] = json!(true);
    }
    if cfg.fork
        && cfg.fork_target
        && cfg.create_context
        && cfg.session_options
        && cfg.session_replace
    {
        list["session_replace"] = json!(true);
    }
    if cfg.hibernate {
        list["hibernate"] = json!(true);
    }
    if cfg.mute {
        list["mute"] = json!(true);
    }
    if cfg.folders {
        list["folders"] = json!(true);
        if cfg.sidebar_detach {
            list["sidebar_detach"] = json!(true);
        }
        if cfg.folder_trash && cfg.trash {
            list["folder_trash"] = json!(true);
        }
        if cfg.folder_defaults {
            list["folder_defaults"] = json!(true);
        }
    }
    if !cfg.selection_review.is_empty() {
        list["selection_review"] = json!(cfg.selection_review);
    }
    if cfg.fork && cfg.review_explain {
        list["review_explain"] = json!(true);
    }
    if cfg.fork {
        list["fork"] = json!(true);
    }
    if cfg.rename {
        list["rename"] = json!(true);
    }
    if cfg.answer_history {
        list["answer_history"] = json!(true);
    }
    if cfg.transcript_search {
        list["transcript_search"] = json!(true);
    }
    if cfg.transcript_follow {
        list["transcript_follow"] = json!(true);
    }
    if cfg.trash {
        list["trash"] = json!(true);
        if cfg.trash_children {
            list["trash_children"] = json!(true);
        }
        if cfg.delete_permanently {
            list["delete_permanently"] = json!(true);
        }
        if cfg.empty_trash {
            list["empty_trash"] = json!(true);
        }
    }
    if cfg.undo {
        list["undo"] = json!(true);
    }
    if cfg.queue_lease {
        list["queue_lease"] = json!(true);
    }
    if cfg.steer && cfg.delivery_steer && cfg.steer_source {
        list["steer_source"] = json!(true);
    }
    if cfg.queue_control {
        list["queue_control"] = json!(true);
    }
    // A text may carry what its author knew of the holds. An open page of this
    // release can meet the release before it, which refuses those fields.
    list["prompt_holds"] = json!(true);
    if cfg.create_context {
        list["create_context"] = json!(true);
    }
    if cfg.send_first {
        list["send_first"] = json!(true);
        // An open page of this release can meet the release before it.
        list["wrap_waiting"] = json!(true);
    }
    if !cfg.project_checks.is_empty() {
        list["project_checks"] = json!(true);
    }
    if cfg.draft_library {
        list["draft_library"] = json!(true);
    }
    if cfg.delivery_policy {
        list["delivery_policy"] = json!(true);
    }
    if cfg.settings_automations && cfg.access_modes {
        list["settings_automations"] = json!(true);
    }
    if cfg.drafts {
        list["drafts"] = json!(true);
        if cfg.draft_order {
            list["draft_order"] = json!(true);
        }
        if cfg.schedule_draft {
            list["schedule_draft"] = json!(true);
        }
        if cfg.move_draft {
            list["move_draft"] = json!(true);
        }
    }
    if cfg.context {
        list["context"] = json!(true);
    }
    if cfg.cache_renewal {
        list["cache_renewal"] = json!(true);
    }
    if cfg.compact && cfg.slash_commands {
        list["compact"] = json!(true);
        if cfg.settings_usage && cfg.settings_quota {
            // An older page reads the first field only, which names Codex.
            for (field, provider) in [
                ("context_display", "codex"),
                ("context_display_antigravity", "antigravity"),
            ] {
                if let Some(display) = routes
                    .values()
                    .filter_map(Route::login)
                    .find_map(|login| login.context_display(provider))
                {
                    list[field] = display;
                }
            }
        }
    }
    let options = cfg.session_options;
    let own: Vec<_> = (routes.values())
        .filter_map(|r| {
            let a = r.account.as_ref().filter(|a| a.fresh())?;
            Some((r.scope.clone(), a.native.clone()?))
        })
        .collect();
    axum::Router::new().route(
        "/v1/projects",
        get(
            move |Extension(caller): Extension<crate::http::Caller>,
                  headers: axum::http::HeaderMap| async move {
                let mut list = list;
                let crate::http::Caller::Person { subject: person } = &caller else {
                    return Err(StatusCode::FORBIDDEN);
                };
                let person = person.clone();
                db.read_with(super::account_names::Names::read)
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                    .over(&mut list);
                // A Machine is offered once it has the credential of the account.
                for (scope, login) in further {
                    if let Some(row) = list["accounts"]
                        .as_array_mut()
                        .and_then(|rows| rows.iter_mut().find(|row| row["scope"] == scope))
                    {
                        row["ready"] = json!(login.current().is_some());
                    }
                }
                for (scope, login, admitted, pi) in portable {
                    if let Some(row) = list["accounts"]
                        .as_array_mut()
                        .and_then(|rows| rows.iter_mut().find(|row| row["scope"] == scope))
                    {
                        row["ready"] = json!(admitted && login.ready());
                        if options
                            && row["ready"] == true
                            && let Some(service) = pi.as_ref()
                        {
                            row["models"] = service
                                .paid_models("matrix-pi-openai")
                                .ok()
                                .flatten()
                                .unwrap_or_default();
                        } else if options
                            && row["ready"] == true
                            && pi.is_none()
                            && let Some(generation) = login.current()
                            && let Some(provider) = row["provider"].as_str()
                            && let Ok(Some(models)) = crate::join::models::account_offer(
                                &db, &scope, provider, generation,
                            )
                        {
                            row["models"] = models;
                        }
                    }
                }
                for (scope, login) in own.iter().filter(|_| options) {
                    let row = list["accounts"]
                        .as_array_mut()
                        .and_then(|rows| rows.iter_mut().find(|row| row["scope"] == *scope));
                    if let Some(row) = row {
                        let known = login.current().and_then(|generation| {
                            crate::join::models::account_offer(
                                &db,
                                scope,
                                "claude-code",
                                generation,
                            )
                            .ok()?
                        });
                        row["models"] = known.unwrap_or_else(crate::join::models::claude_offer);
                    }
                }
                if let Some(accounts) = list["accounts"].as_array_mut()
                    && options
                {
                    let mut models = None;
                    for row in accounts {
                        if row["provider"] == "antigravity" {
                            if models.is_none() {
                                models = crate::join::models::offer(&db).ok();
                            }
                            row["models"] = models.clone().unwrap_or_default();
                        }
                    }
                }
                if let Some(settings) = agent_settings
                    && let crate::http::Caller::Person { subject } = caller
                {
                    if agent_profiles {
                        list["agent_profiles"] = json!(
                            db.read_with(|tx| crate::join::profiles::list(tx, &subject))
                                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                        );
                    }
                    if routing {
                        list["automatic_review"] = db
                            .read_with(|tx| {
                                let (_, config) = crate::join::skills::read(tx, &subject)?;
                                let providers: Vec<_> = list["accounts"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(|a| a["provider"].as_str())
                                    .filter(|p| {
                                        matches!(*p, "codex" | "antigravity" | "claude-code")
                                    })
                                    .map(str::to_owned)
                                    .collect();
                                Ok(crate::join::route_review::catalog(
                                    &config.review,
                                    &providers,
                                ))
                            })
                            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                    }
                    list["settings_agents"] = json!(true);
                    list["agent_catalog"] = settings
                        .catalog(&live, &standing, &db, &subject)
                        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                    let origin = settings
                        .memory_origin(&standing, &db, &subject)
                        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                    if !origin.is_empty() {
                        list["memory_configured"] = json!(origin);
                    }
                }
                Ok(unchanged(&person, list, &headers))
            },
        ),
    )
}

/// The list, or only that the one the page still has is the same. The mark
/// names the person too. A page that does not know this gets the plain list.
fn unchanged(
    person: &str,
    list: serde_json::Value,
    headers: &axum::http::HeaderMap,
) -> axum::response::Response {
    use axum::{Json, http::StatusCode, response::IntoResponse};
    let mark = crate::http::reads(headers, "versions")
        .then(|| crate::http::version(&(person, &list)))
        .flatten()
        .and_then(|v| axum::http::HeaderValue::from_str(&v).ok());
    let Some(mark) = mark else {
        return Json(list).into_response();
    };
    let mut answer = if headers.get("matrix-known") == Some(&mark) {
        StatusCode::NO_CONTENT.into_response()
    } else {
        Json(list).into_response()
    };
    answer.headers_mut().insert("matrix-version", mark);
    answer
}

pub(super) fn connect(
    (push, enter): (Option<session_push::Push>, super::mcp::Enter),
    cfg: &Config,
    db: Journal,
    catalog: Arc<pack_host::Catalog>,
    stop: watch::Receiver<bool>,
    pins: &super::extension::Catalog,
    traces: Option<crate::join::traces::Traces>,
) -> Result<(Joined, Arc<Machines>, axum::Router)> {
    let time = Time::new();
    let mut configured = cfg.accounts.clone();
    if let Some(a) = &cfg.account {
        configured.insert(cfg.scope.clone(), a.clone());
    }
    let mut shared = Vec::new();
    if !db.needs_review() {
        let mut prepared = Vec::new();
        let matched = pin_routes(&db, cfg, &configured)?;
        for (scope, a) in &mut configured {
            if !matched.contains(scope) {
                eprintln!("Account placement changed, admission closed");
                continue;
            }
            match prepare(a, scope, cfg, &catalog, &db) {
                Ok(native) => prepared.push((scope.clone(), native)),
                Err(_) => eprintln!("Account placement unavailable"),
            }
        }
        shared = share(cfg, &configured, &mut prepared, &db)?;
        for (scope, native) in prepared {
            if let Some(a) = configured.get_mut(&scope) {
                a.native = Some(Arc::new(native));
            }
        }
    }
    let store = login::Login::store(
        db.clone(),
        configured.values().filter_map(|a| a.native.as_deref()),
    );
    let authority = Arc::new(Authority::new(store, time.clone()));
    for a in configured.values_mut() {
        a.everyday = cfg.everyday.clone();
    }
    // The account opens under its own name before its other places join it.
    let mut opened = std::collections::BTreeSet::new();
    for (scope, a) in &configured {
        if a.native.is_some()
            && !a.another_place(scope)
            && authority
                .open(scope, a.policy.clone(), &a.extras(), db.older(scope)?)
                .is_ok()
            && authority.admission(scope, Some(a.admitted)).is_ok()
        {
            opened.insert(scope.clone());
        }
    }
    for (scope, a) in &configured {
        if let Some(name) = a.one_sign_in.as_ref().filter(|name| *name != scope)
            && a.native.is_some()
            && opened.contains(name)
            && authority.share(scope, name).is_ok()
        {
            opened.insert(scope.clone());
        }
    }
    let mut routes = std::collections::BTreeMap::new();
    let notices = join::order::Notices::new();
    let mut members = std::collections::BTreeMap::new();
    let memory_defaults = Arc::new(cfg.memory_defaults());
    // Worker and code connections must share one router, including on a
    // Machine with no local account routes.
    let mut execution = None;
    let heads = if cfg.heads.is_empty() || db.needs_review() {
        None
    } else {
        let network =
            crate::execution::Network::heads(db.clone(), cfg.head_targets(), cfg.scope.clone())?;
        execution = Some(Arc::new(network));
        execution.clone()
    };
    let limits = cfg.everyday.account().limits;
    for (scope, a) in configured {
        let provider = a.provider.clone();
        let machine = a.place.machine.clone();
        let account = opened.contains(&scope).then_some(a);
        let catalog = catalog.clone();
        let account = account.map(Arc::new);
        let guard = Guard { stop: stop.clone() };
        let gate = guard.clone();
        let gate_db = db.clone();
        let auth = authority.clone();
        let key = scope.clone();
        let configured = account.clone();
        let logins = account.clone();
        let confirmed = account.clone();
        let firsts = (account.clone(), authority.clone(), scope.clone());
        let vault = account
            .as_ref()
            .and_then(|a| a.native.as_ref()?.shared())
            .is_some();
        let notices_account = account.clone();
        let notices_auth = authority.clone();
        let notices_key = scope.clone();
        let notices_time = time.clone();
        let announced = Arc::<AtomicU32>::default();
        let capacity = announced.clone();
        let preview = move |session: &str| {
            let a = notices_account.clone()?;
            let state = notices_auth.state(&notices_key).ok()?;
            let turn = ac::Attempt {
                id: "preview".into(),
                number: 0,
                worker: None,
                session: session.into(),
                place: a.place.clone(),
                login: 0,
                groups: None,
                by: ac::By::Unasked,
                kind: ac::Kind::Turn,
            };
            let mut policy = a.current();
            localize(&a, &state, &capacity, &mut policy);
            Some((policy, state, notices_time.now(), turn))
        };
        let places = preview.clone();
        let clock = time.clone();
        let mut service = Joined::new(db.clone(), catalog, scope.clone());
        if let Some(network) = heads.as_ref().filter(|_| cfg.is_head(&machine)) {
            service = service.with_head(network, &machine)?;
        }
        let service = service
            .with_traces(traces.clone())
            .with_profiles(cfg.agent_profiles)
            .with_steer(cfg.steer)
            .with_push(push.clone())
            .with_projects(&cfg.projects, &machine)
            .with_idle_plugins(cfg.provider_kinds().map(|(digest, _)| digest))
            .with_idle_delay(cfg.idle_hibernate_ms)
            .with_everyday(cfg.everyday.handle())
            .with_options(cfg.session_options)
            .with_modes(cfg.access_modes)
            .with_offers(cfg.offers())
            .with_login_generation(move || logins.as_ref()?.generation())
            .with_vault(vault)?
            .with_confirmed_credential(move || {
                confirmed.as_ref()?.native.as_ref()?.confirmed_credential()
            })
            .with_first_login(move || {
                let a = firsts.0.as_ref()?;
                a.native
                    .as_ref()?
                    .first(signed_in(a, &firsts.1, &firsts.2)?)
            })
            .with_provider_kinds(cfg.provider_kinds())
            .with_gateway_account(account.as_ref().is_some_and(|a| a.gateway_account()))
            .with_own_subscription(account.as_ref().is_some_and(|a| a.fresh()))
            .with_clock(now)
            .hosted(&cfg.scope)
            .with_notice_gate(move |session| {
                preview(session)
                    .is_some_and(|(a, state, now, turn)| state.notice_fits(&a, &now, &turn))
            })
            .with_notice_places(move |session| {
                let (a, state, now, turn) = places(session).ok_or(ac::Reason::NotOpen)?;
                state.notice_waits_for(&a, &now, &turn)
            })
            .with_admission(move |session| {
                let Some(a) = &configured else {
                    return StartGate::Held;
                };
                let Ok(state) = auth.state(&key) else {
                    return StartGate::Held;
                };
                if !gate.valid()
                    || !a.admitted
                    || (matches!(
                        a.provider.as_str(),
                        "matrix-pi-openai" | "matrix-pi-deepseek" | "claude-deepseek"
                    ) && !a.paid_ready())
                    || state.admitted == Some(false)
                    || state.owner != ac::Owner::New
                    || !protected::moved(a, &state)
                {
                    return StartGate::Held;
                }
                // Not granted yet: between a sign-in on any Machine of the account
                // and its admission. What is asked for then only waits.
                if state.admitted.is_none()
                    || !state
                        .logins
                        .get(&a.place.machine)
                        .is_some_and(|l| a.holds_login(l))
                {
                    // A sign-out keeps the entry. A sign-in makes it usable again
                    // before its admission, and a restart leaves it as it was.
                    return if state
                        .logins
                        .get(&a.place.machine)
                        .is_some_and(|login| !login.usable)
                    {
                        StartGate::LoginLost
                    } else {
                        StartGate::LoginPending
                    };
                }
                if state
                    .hold_for(a.groups(&gate_db, session).as_ref())
                    .is_some()
                {
                    return StartGate::AccountHold;
                }
                if state.brake_unseen {
                    return StartGate::Brake;
                }
                // The persisted flag only clears on the next authority operation.
                // Apply the same monotonic window as admission before that operation.
                if state.looping {
                    let Some(opened) = state.opened else {
                        return StartGate::Brake;
                    };
                    let at = clock.now();
                    let left = a
                        .policy
                        .brake_window_ms
                        .saturating_sub(at.up_ms.saturating_sub(opened.up_ms));
                    if left > 0 {
                        return StartGate::CrashUntil(at.day_ms.saturating_add(left));
                    }
                }
                StartGate::Open
            });

        let mut service = if cfg.agent_calls.is_some() {
            service.with_person_prompts()
        } else {
            service
        };
        if cfg.uploads {
            service = service.with_uploads();
        }
        if cfg.link.is_some() {
            service = service.with_link(&cfg.signin.owner)?;
        }
        if cfg.session_provider_update && cfg.session_reload {
            if cfg.automatic_updates {
                service.auto_machine = Some(machine.clone());
            }
            service.installed_update = account
                .as_ref()
                .filter(|a| matches!(a.provider.as_str(), "codex" | "antigravity") || a.fresh())
                .map(|a| {
                    (
                        a.provider_version.clone(),
                        a.provider_generation_digest.clone(),
                    )
                });
        }
        if cfg.session_memory {
            service.memory = Some(Arc::default());
            service.memory_defaults = memory_defaults.clone();
        }
        if cfg.settings_automations && cfg.access_modes && provider == "codex" {
            service.automation_account = account
                .as_ref()
                .filter(|a| {
                    a.native
                        .as_ref()
                        .is_some_and(|login| login.automation_subscription())
                })
                .map(|a| (cfg.signin.owner.clone(), a.uuid().to_owned()));
        }
        service.notices = notices.clone();
        if let Some(target) = &cfg.execution
            && !db.needs_review()
        {
            service = service.attach_execution(target, &machine, &provider, &mut execution)?;
        }
        members.insert(scope.clone(), (provider, service.clone()));
        routes.insert(
            scope.clone(),
            Route {
                announced,
                machine,
                service,
                scope,
                account,
                time: time.clone(),
                guard,
                authority: authority.clone(),
                places: Arc::default(),
            },
        );
    }
    for one in &shared {
        let places: Arc<std::sync::OnceLock<Vec<Joined>>> = Arc::default();
        let of = |r: &&mut Route| r.login().and_then(login::Login::stands_for) == Some(&one.scope);
        let mut all = Vec::new();
        for route in routes.values_mut().filter(of) {
            all.push(route.service.clone());
            route.places = places.clone();
        }
        let _ = places.set(all);
    }
    let mut service = Joined::new(db.clone(), catalog, cfg.scope.clone())
        .with_traces(traces.clone())
        .with_provider_kinds(cfg.provider_kinds())
        .with_clock(now)
        .with_options(cfg.session_options)
        .with_modes(cfg.access_modes)
        .with_offers(cfg.offers())
        .directory(members);
    if let Some(network) = &execution {
        service = service.with_relay(network);
    }
    service.memory_defaults = memory_defaults;
    if !db.needs_review()
        && !db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='service_workspace_upgrade')",
                [],
                |r| r.get::<_, bool>(0),
            )?)
        })?
    {
        for route in routes.values().filter(|r| r.account.is_some()) {
            route.journal().upgrade_workspace()?;
        }
        db.write_with(|tx| Ok(tx.execute_batch(UPGRADE_SCHEMA)?))?;
    }
    if !db.needs_review() {
        join::forget_load_readings(&db)?;
    }
    if cfg.uploads {
        service = service.with_uploads();
    }
    if cfg.link.is_some() {
        service = service.with_link(&cfg.signin.owner)?;
    }
    service.notices = notices;
    ensure!(
        !cfg.review_routing
            || (cfg.settings_agents
                && cfg.settings_integration
                && cfg.session_options
                && cfg
                    .agent_calls
                    .is_some_and(|p| p.mode == super::calls::Mode::Reviews)),
        "review routing requires settings, session options and review calls"
    );
    service.review_routing = cfg.review_routing;
    service.agent_profiles = cfg.agent_profiles;
    service.settings_agents = cfg.settings_agents;
    service.session_tiers = cfg.session_tiers;
    service.settings_integration = super::skills::enabled(cfg);
    let machines = Machines::new(
        cfg,
        db.clone(),
        stop.clone(),
        shared.clone(),
        traces,
        |id| Adapter {
            shared: shared.clone(),
            original: cfg.scope.clone(),
            execution: execution.clone().filter(|network| network.participates(id)),
            machine: id.into(),
            db: db.clone(),
            auth: authority.clone(),
            routes: routes
                .iter()
                .filter(|(_, r)| r.account.is_some() && r.machine == id)
                .map(|(k, r)| (k.clone(), r.clone()))
                .collect(),
        },
    )?;
    let quotas = (cfg.settings_usage && cfg.settings_quota)
        .then(|| Quotas::new(&routes, machines.clone(), db.clone()));
    if let Some(policy) = cfg.agent_calls {
        super::mcp::install(
            enter,
            cfg,
            policy,
            &machines,
            &service,
            &routes,
            quotas.as_ref().map(Arc::downgrade),
        )?;
    }
    let translation = super::translation::routes(cfg, db.clone(), stop.clone())?;
    let mut controls = choices(pins, cfg, db.clone(), &routes, translation.is_some());
    controls = controls.merge(dashboard::fleet::routes(cfg, &routes, machines.clone()));
    if cfg.settings_observability {
        controls = controls.merge(ui_history::routes(cfg));
    }
    controls = controls.merge(agents::profiles(cfg, &routes, db.clone())?);
    controls = controls.merge(agents::routes(cfg, &routes, db.clone()));
    controls = controls.merge(agent_use::routes(cfg, &routes, db.clone()));
    controls = controls.merge(super::skills::routes(cfg, db.clone()));
    if let Some(translation) = translation {
        controls = controls.merge(translation);
    }
    if let Some(quotas) = &quotas {
        tasks::spawn(quotas.clone().run(stop.clone()));
    }
    controls = controls.merge(dashboard::routes(
        cfg,
        &routes,
        db.clone(),
        machines.clone(),
        quotas,
    ));
    let mut tasks = Vec::new();
    for one in shared {
        let mut stop = stop.clone();
        let machines = machines.clone();
        tasks::spawn(async move {
            loop {
                let (machines, account) = (machines.clone(), one.clone());
                let _ = tasks::blocking(move || machines.deliver(&account)).await;
                tokio::select! {
                    _ = stop.changed() => return,
                    () = one.due() => {}
                }
            }
        });
    }
    tasks::spawn(follow_limits(
        cfg.everyday.clone(),
        limits,
        routes.values().cloned().collect(),
        stop.clone(),
    ));
    for (scope, route) in routes {
        if !cfg.projects.is_empty() || scope != cfg.scope || !cfg.accounts.is_empty() {
            controls = controls.nest(
                &format!("/accounts/{scope}"),
                crate::http::router(service.selected(&scope)),
            );
        }
        // Keep the configured Machine’s evidence visible even when admission is closed.
        ensure!(
            route
                .service
                .floor
                .set(machines.link(&route.machine).floor_reader())
                .is_ok(),
            "duplicate floor reader"
        );
        ensure!(
            route
                .service
                .line
                .set(machines.link(&route.machine).line_reader())
                .is_ok(),
            "duplicate line reader"
        );
        controls = controls.merge(admin::routes(cfg, machines.clone(), route.clone())?);
        let Route {
            account,
            service,
            guard,
            ..
        } = route;
        let stop = stop.clone();
        if let Some(a) = account {
            let peers = machines.clone();
            let joined = service.clone();
            tasks.push(tasks::spawn(async move {
                let link = peers.link(&a.place.machine);
                let bind = |request: &Request| {
                    if request.action == Action::StopSession
                        || !guard.valid()
                        || joined.provider_id(&request.attempt.session).as_ref().ok()
                            != Some(&a.provider)
                    {
                        return false;
                    }
                    request.action != Action::Start
                        || (a.generation().is_some()
                            && peers.prepared(&a.place.machine,&joined,&request.attempt.session,(&a.provider=="antigravity").then_some(&a.provider_account_id))
                            && {
                                let mut binding = a.binding(&scope, request);
                                joined.launch_settings(&request.attempt.session, &mut binding.launch).is_ok()
                                    && link.bind(binding).is_ok()
                            })
                };
                let mut stop = stop;
                while joined
                    .dispatch_bound(link, stop.clone(), bind, &peers.outgoing)
                    .await
                    .is_err()
                {
                    eprintln!("Machine recovery pending");
                    tokio::select! {_=stop.changed()=>break,_=clock::sleep(Duration::from_secs(1))=>{}}
                }

            }));
        }
    }
    tasks::spawn(close_last(tasks, stop, move || {
        if authority.close().is_err() {
            eprintln!("account close incomplete")
        }
    }));
    Ok((service, machines, controls))
}
/// A planned stop must never count as a crash: two of those hold every start
/// for minutes. The process waits for `held` before it exits, and a stuck task
/// leaves the close enough of the ten seconds of `drain`.
async fn close_last(
    tasks: Vec<tokio::task::JoinHandle<()>>,
    mut held: watch::Receiver<bool>,
    close: impl FnOnce(),
) {
    let all = async {
        for t in tasks {
            let _ = t.await;
        }
    };
    tokio::pin!(all);
    let done = tokio::select! {
        () = &mut all => true,
        _ = held.changed() => {
            clock::timeout(Duration::from_secs(8), all).await.is_ok()
        }
    };
    if !done {
        eprintln!("account close did not wait for every task");
    }
    close();
    drop(held);
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn a_planned_stop_closes_the_accounts_before_the_exit() {
    for stuck in [false, true] {
        let (signal, stop) = watch::channel(false);
        let mut own = stop.clone();
        let task = tasks::spawn(async move {
            let _ = own.changed().await;
            drop(own);
            if stuck {
                std::future::pending::<()>().await;
            }
        });
        let (closed, seen) = tokio::sync::oneshot::channel();
        tasks::spawn(close_last(vec![task], stop, move || {
            let _ = closed.send(());
        }));
        tokio::task::yield_now().await;
        let start = clock::Instant::now();
        super::drain(signal).await;
        assert!(start.elapsed() < Duration::from_secs(10));
        let mut seen = seen;
        assert!(seen.try_recv().is_ok(), "left before the close");
    }
}
/// An edit of the everyday file reaches the authority without a restart.
async fn follow_limits(
    everyday: Everyday,
    mut applied: Option<ac::Limits>,
    routes: Vec<Route>,
    mut stop: watch::Receiver<bool>,
) {
    let mut edits = everyday.handle().subscribe_live_changes();
    let mut again = false;
    loop {
        let limits = everyday.account().limits;
        if again || limits != applied {
            again = false;
            for route in routes.iter().filter(|r| r.account.is_some()) {
                let r = route.clone();
                let done = tasks::blocking(move || {
                    let a = r.account.as_ref()?;
                    r.authority.configure(&r.scope, &a.extras()).ok()
                });
                // Until it is stored the account is closed, so try again.
                again |= !matches!(done.await, Ok(Some(())));
                route.wake();
            }
            applied = limits;
        }
        tokio::select! {
            _ = stop.changed() => return,
            _ = clock::sleep(Duration::from_secs(1)), if again => {},
            edit = edits.changed() => if edit.is_err() { return },
        }
    }
}

fn prepare(
    a: &mut Account,
    scope: &str,
    cfg: &Config,
    catalog: &pack_host::Catalog,
    db: &Journal,
) -> Result<login::Login> {
    let pin = catalog.pin(&a.provider)?;
    let kind = if a.provider == "matrix-pi-anthropic" {
        join::ProviderKind::PiAnthropic
    } else if a.provider == "matrix-pi-openai" {
        join::ProviderKind::PiOpenAi
    } else if matches!(
        a.provider.as_str(),
        "codex-deepseek" | "deepseek-harness" | "matrix-pi-deepseek" | "claude-deepseek"
    ) {
        join::ProviderKind::DeepSeek
    } else if matches!(a.provider.as_str(), "grok") {
        join::ProviderKind::Grok
    } else if protected::covers(&a.provider) {
        join::ProviderKind::Claude
    } else if a.provider == "codex" {
        join::ProviderKind::Codex
    } else {
        join::ProviderKind::Antigravity
    };
    ensure!(
        cfg.provider_kinds()
            .any(|(d, k)| d == pin.digest() && k == kind)
            && pin.manifest().machine_program.is_some()
            && pin.manifest().version == a.provider_version
            && ["start_worker", "login"].iter().all(|right| pin
                .manifest()
                .requested_rights
                .iter()
                .any(|s| s == right)),
        "unavailable provider"
    );
    a.policy = a.effective()?;
    let login = login::Login::open(a, db.clone(), scope)?;
    ensure!(
        cfg.settings_logout.is_empty(),
        "Account logout is unavailable"
    );
    Ok(login)
}
/// Give every place of an account with one sign-in the same vault entry. A
/// place whose account is not there has no sign-in at all.
fn share(
    cfg: &Config,
    accounts: &std::collections::BTreeMap<String, Account>,
    prepared: &mut Vec<(String, login::Login)>,
    db: &Journal,
) -> Result<Vec<Arc<login::Shared>>> {
    let mut found: Vec<Arc<login::Shared>> = Vec::new();
    if !accounts.values().any(|a| a.one_sign_in.is_some()) {
        return Ok(found);
    }
    let vault = cfg
        .account_vault
        .as_deref()
        .and_then(|path| account_vault::Vault::open(path).ok());
    for (scope, login) in prepared.iter() {
        let a = &accounts[scope];
        if a.one_sign_in.as_ref() == Some(scope) {
            let places = accounts
                .values()
                .filter(|place| place.one_sign_in.as_ref() == Some(scope))
                .map(|place| place.place.machine.clone())
                .collect();
            let packages = cfg
                .provider_kinds()
                .filter(|(_, kind)| *kind == join::ProviderKind::Codex)
                .map(|(digest, _)| digest)
                .collect();
            let db = db.clone();
            match login::Shared::open(login, a, db, scope, vault.as_ref(), places, packages) {
                Ok(shared) => found.push(Arc::new(shared)),
                Err(e) if a.provider != "codex" => return Err(e),
                Err(_) => eprintln!("One sign-in for all Machines unavailable"),
            }
        }
    }
    let mut ready = Vec::new();
    for (scope, mut login) in prepared.drain(..) {
        if let Some(name) = &accounts[&scope].one_sign_in {
            let Some(shared) = found.iter().find(|s| s.scope == *name) else {
                // The place of before goes on with its native sign-in.
                if name == &scope {
                    ready.push((scope, login));
                }
                continue;
            };
            if name != &scope {
                db.share(&scope, name)?;
            }
            login.join(shared.clone(), db.clone(), &scope)?;
        }
        ready.push((scope, login));
    }
    *prepared = ready;
    Ok(found)
}
fn pin_routes(
    db: &Journal,
    cfg: &Config,
    accounts: &std::collections::BTreeMap<String, Account>,
) -> Result<std::collections::BTreeSet<String>> {
    db.write_with(|tx| {
        tx.execute_batch(
            ROUTES_SCHEMA
        )?;
        let service = &cfg.service_id;
        tx.execute("INSERT OR IGNORE INTO service_identity VALUES(1,?,?)", (service, &cfg.scope))?;
        let same:bool=tx.query_row("SELECT service=? AND original=? FROM service_identity WHERE id=1",
            (service,&cfg.scope),|r|r.get(0))?;
        ensure!(same,"changed service identity");

        let mut matched=std::collections::BTreeSet::new();
        for (scope,a) in accounts {
            // A further place of an account keeps the account's own row as it
            // is, also for a service that knows one place only.
            let account=if a.another_place(scope) {format!("{}@{}",a.uuid(),a.place.machine)} else {a.uuid().to_owned()};
            let values=(scope,&a.provider,&account,&a.place.machine);
            tx.execute("INSERT OR IGNORE INTO service_routes VALUES(?,?,?,?)",values)?;
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_routes WHERE scope=? AND provider=? AND account=? AND machine=?)",
                values, |r|r.get::<_,bool>(0))? {
                matched.insert(scope.clone());
            }
        }
        Ok(matched)
    })
}

#[cfg(test)]
#[path = "../../../service/tests/join/policy.rs"]
mod settings;

#[test]
fn person_release_reopens_the_same_route_without_sending() -> Result<()> {
    use serde_json::json;
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("ledger"), &root.path().join("witness"))?;
    Joined::install_events(&db)?;
    let scope = "scope";
    let session = "n-a";
    db.write_with(|tx|{
        let registration=json!({"owner":{"Agent":"creator"},"provider":"fixture","digest":"digest","creation":"setup"});
        tx.execute("INSERT INTO service_sessions VALUES(?,?)",(session,serde_json::to_vec(&registration)?))?;
        Ok(())
    })?;
    let mut account: Account = serde_json::from_value(
        json!({"policy":settings::policy(),"place":settings::place(),
        "plugin":{},"provider_directory":"/test","provider_policy":"/policy","auth_contract_fingerprint":"contract","admitted":true,"provider":"fixture","provider_account_id":"default",
        "provider_version":"1","provider_generation_digest":"digest","generation":"build","cwd":"/"}),
    )?;
    let rule = json!([{"reason":"rate_limited","lift":"person","least_ms":0,"untold_ms":0,"by_group":true}]);
    let limited = serde_json::from_value(rule)?;
    account
        .policy
        .signals
        .insert("rate_limited".into(), limited);
    let time = Time::new();
    let authority = Arc::new(Authority::new(db.clone(), time.clone()));
    authority
        .open(scope, account.effective()?, &[], None)
        .unwrap();
    let (_tx, stop) = watch::channel(false);
    let mut route = Route {
        announced: Arc::default(),
        machine: "node".into(),
        scope: scope.into(),
        service: Joined::new(db.clone(), Arc::default(), scope.into()),
        guard: Guard { stop },
        time,
        account: Some(Arc::new(account)),
        authority,
        places: Arc::default(),
    };
    let allowed = |route: &Route, action: Action| {
        route
            .guard(&Request {
                attempt: actor_contract::Attempt {
                    session: session.into(),
                    epoch: 1,
                    attempt_id: "op".into(),
                    number: 1,
                },
                action,
            })
            .is_ok()
    };
    assert!(allowed(&route, Action::Start));
    route.stop_workers(scope);
    route
        .authority
        .signal(
            scope,
            ac::Signal {
                name: "suspended".into(),
                group: None,
                login: None,
                for_ms: None,
            },
        )
        .unwrap();
    assert!(!allowed(&route, Action::Start));
    assert!(!allowed(&route, Action::Prompt("text".into())));
    assert!(allowed(&route, Action::Cancel));
    assert!(!allowed(&route, Action::StopSession));
    let holds = route.authority.state(scope).unwrap().holds;
    assert!(holds.iter().any(|h| h.reason == END_WORKERS));
    let mut claude = route.clone();
    Arc::make_mut(claude.account.as_mut().unwrap()).provider = "claude-code".into();
    for hold in holds {
        let release = || {
            serde_json::from_value(
                json!({"tag":"release","id":hold.id.to_string(),"reason":hold.reason}),
            )
            .unwrap()
        };
        assert!(matches!(
            claude.operate("local", release(), false, |_| unreachable!()),
            Err(axum::http::StatusCode::FORBIDDEN)
        ));
        assert!(
            route
                .authority
                .state(scope)
                .unwrap()
                .holds
                .iter()
                .any(|h| h.id == hold.id)
        );
        assert!(
            route
                .authority
                .release(scope, hold.id, ac::By::Program)
                .is_err()
        );
        claude
            .operate("person:owner", release(), false, |_| unreachable!())
            .unwrap();
    }
    assert!(allowed(&route, Action::Start));
    assert!(db.unclaimed(0, 1)?.is_empty());
    // One usage group of Antigravity leaves the other one open.
    let mut google = route.clone();
    Arc::make_mut(google.account.as_mut().unwrap()).provider = "antigravity".into();
    let register = |provider: &str| {
        db.write_with(|tx| {
            let body = json!({"owner":{"Agent":"creator"},"provider":provider,"digest":"digest","creation":"setup"});
            tx.execute("UPDATE service_sessions SET registration=?", [serde_json::to_vec(&body)?])?;
            Ok(())
        })
    };
    register("antigravity")?;
    let choose = |model: &str| {
        db.write_with(|tx| {
            tx.execute(
                "INSERT INTO service_options(session,name,desired,revision) VALUES(?,'model',?,1)
                 ON CONFLICT(session,name) DO UPDATE SET desired=excluded.desired",
                (session, json!(model).to_string()),
            )?;
            Ok(())
        })
    };
    let refuse = |name: &str, group: Option<&str>| {
        let signal = ac::Signal {
            name: name.into(),
            group: group.map(Into::into),
            login: None,
            for_ms: None,
        };
        google.authority.signal(scope, signal).unwrap();
    };
    refuse("rate_limited", Some("gemini"));
    for (model, open) in [
        ("gemini-4-neon", false),
        ("claude-sonnet-5-5", true),
        ("gemini-pro-orchestrator", false),
    ] {
        choose(model)?;
        assert_eq!(allowed(&google, Action::Start), open, "{model}");
    }
    choose("claude-sonnet-5-5")?;
    refuse("unknown_refusal", Some("gemini"));
    assert!(!allowed(&google, Action::Start));
    for hold in google.authority.state(scope).unwrap().holds {
        google
            .authority
            .release(scope, hold.id, ac::By::Person)
            .unwrap();
    }
    register("fixture")?;
    Arc::make_mut(route.account.as_mut().unwrap()).admitted = false;
    assert!(!allowed(&route, Action::Start));
    assert!(allowed(&route, Action::Cancel));
    assert!(!allowed(&route, Action::StopSession));
    Ok(())
}

#[test]
fn claude_requires_unknown_holds_before_admission() -> Result<()> {
    use serde_json::json;
    let mut a: Account = serde_json::from_value(json!({
        "policy":settings::policy(), "place":settings::place(), "plugin":{},
        "provider_directory":"/test","provider_policy":"/policy",
        "auth_contract_fingerprint":"contract","admitted":false,
        "provider":"claude-code","provider_account_id":"default",
        "provider_version":"1","provider_generation_digest":"digest",
        "generation":"build","cwd":"/"
    }))?;
    assert!(a.effective()?.unlisted_signal_holds);
    a.policy.unlisted_signal_holds = false;
    for name in [
        "claude",
        "Claude-Code",
        "claude-deepseek",
        "matrix-pi-anthropic",
        "anthropic",
    ] {
        a.provider = name.into();
        for plugin in [false, true] {
            a.plugin.unlisted_signal_holds = plugin;
            assert!(a.effective().is_err(), "{name}, plugin {plugin}");
        }
    }
    a.provider = "codex".into();
    a.plugin.unlisted_signal_holds = false;
    // All effective policies must hold unknown signals. For Codex the plugin
    // may supply that rule. Claude also requires it in the host policy.
    assert!(a.effective().is_err());
    a.plugin.unlisted_signal_holds = true;
    assert!(a.effective()?.unlisted_signal_holds);
    Ok(())
}

#[test]
fn pi_limits_require_a_person() -> Result<()> {
    let mut policy: ac::Policy = serde_json::from_str(include_str!(
        "../../../../host/accounts/matrix-pi-openai.json"
    ))?;
    policy.places.insert(settings::place());
    let mut a: Account = serde_json::from_value(serde_json::json!({
        "policy":policy, "place":settings::place(), "plugin":{},
        "provider_directory":"/test","provider_policy":"/policy",
        "auth_contract_fingerprint":"contract","admitted":false,
        "provider":"matrix-pi-openai","provider_account_id":"default",
        "provider_version":"1","provider_generation_digest":"digest",
        "generation":"build","cwd":"/"
    }))?;
    a.one_sign_in = Some("scope".into());
    let concurrent = a.effective()?;
    assert!(concurrent.limits.sessions_at_once > 1 && concurrent.limits.turns_at_once > 1);
    assert!(!a.paid_ready());
    a.policy.alone.restarts = 1;
    assert!(a.effective().is_err());
    a.policy.alone.restarts = 0;
    a.one_sign_in = None;
    a.policy.limits.sessions_at_once = 1;
    a.policy.limits.turns_at_once = 1;
    a.effective()?;
    a.policy.limits.turns_at_once = 2;
    assert!(a.effective().is_err());
    Ok(())
}

pub const ROUTES_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS service_routes(
                scope TEXT PRIMARY KEY,provider TEXT NOT NULL,account TEXT NOT NULL UNIQUE,machine TEXT NOT NULL
             ) STRICT;
             CREATE TABLE IF NOT EXISTS service_identity(
                id INTEGER PRIMARY KEY,service TEXT NOT NULL,original TEXT NOT NULL
             ) STRICT;";

pub const UPGRADE_SCHEMA: &str = "CREATE TABLE service_workspace_upgrade(done INTEGER) STRICT";

impl Route {
    pub(super) fn memory_service(&self) -> Option<&Joined> {
        self.account.as_ref()?;
        self.service.memory.as_ref()?;
        Some(&self.service)
    }
}

// For the read-only preview only. The authority retains the global limit.
fn start_limit(global: u32, local: Option<u32>, remote: usize) -> u32 {
    local.map_or(global, |n| {
        global.min(n.saturating_add(u32::try_from(remote).unwrap_or(u32::MAX)))
    })
}

// The authority counts starts across all placements, even if the outcome
// is unknown. Subtract remote occupants from both sides of its comparison:
// total < min(global, remote + announced) iff both budgets have room.
// Each Machine serializes writes through one link. The authority checks
// the unchanged global policy again across links when granting the lease.
fn localize(a: &Account, state: &ac::State, announced: &AtomicU32, policy: &mut ac::Policy) {
    if a.provider != "antigravity" && !a.fresh() {
        return;
    }
    let remote = state
        .sessions
        .values()
        .filter_map(|s| s.start.as_ref())
        .filter(|entry| entry.attempt.place.machine != a.place.machine)
        .count();
    let n = &mut policy.limits.sessions_at_once;
    *n = start_limit(*n, Some(announced.load(Ordering::Acquire)), remote);
}

#[test]
fn google_places_cannot_be_borrowed_across_machines() {
    assert_eq!(start_limit(8, Some(2), 0), 2);
    assert_eq!(start_limit(8, Some(2), 3), 5);
    assert_eq!(start_limit(8, Some(6), 2), 8);
    assert_eq!(start_limit(8, Some(6), 0), 6);
    assert_eq!(start_limit(8, Some(0), 0), 0);
    assert_eq!(start_limit(2, Some(6), 0), 2);
    assert_eq!(start_limit(256, None, 0), 256);
}
