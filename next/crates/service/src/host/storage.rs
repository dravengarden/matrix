//! A service scope has one native placement. No implicit account or handover.
#[path = "account.rs"]
mod admin;
#[path = "login.rs"]
pub(super) mod login;
use super::{Config, machine::Machines, now};
use crate::join::{self, Joined, MachineJournal, MachineRoute, StartGate};
use account_authority::{self as ac, Clock};
use anyhow::{Result, ensure};
use ledger::Journal;
use machine_link::{Action, Admission, Error, Gate, Request, Session};
use machine_wire::StartSession;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::watch;

#[derive(serde::Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Account {
    policy: ac::Policy,
    plugin: ac::Extra,
    place: ac::Place,
    provider_directory: std::path::PathBuf,
    provider_policy: std::path::PathBuf,
    auth_contract_fingerprint: String,
    #[serde(skip)]
    native: Option<Arc<login::Login>>,
    admitted: bool,
    provider: String,
    provider_account_id: machine_wire::ProviderAccountId,
    provider_version: String,
    provider_generation_digest: String,
    generation: String,
    cwd: String,
}
// Preserve the stop obligation across restarts, including workers whose
// first authenticated snapshot arrives after the refusal.
const END_WORKERS: &str = "end_account_workers";
impl Account {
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
                own_login_allowed: self.policy.own_login_allowed,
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
        policy.check().map_err(anyhow::Error::msg)?;
        Ok(policy)
    }
    pub fn validate(&self, cfg: &Config) -> Result<()> {
        if machine_link::vendor(&self.provider) == Some(machine_link::Vendor::Anthropic) {
            ensure!(
                super::config::anthropic_machine(&cfg.floors)? == Some(self.place.machine.as_str()),
                "Anthropic Machine mismatch"
            );
        }
        ensure!(
            cfg.machines.len() == 1 + usize::from(cfg.execution.is_some())
                && cfg
                    .execution
                    .as_ref()
                    .is_none_or(|t| t.worker == self.place.machine)
                && cfg.machines.contains_key(&self.place.machine)
                && self.effective()?.places.contains(&self.place)
                && !self.provider_account_id.is_default()
                && self.provider == "codex"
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
    fn generation(&self) -> Option<u64> {
        self.native.as_ref()?.current()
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
pub(super) type Adapter = MachineJournal<Route>;
#[derive(Clone)]
pub(super) struct Route {
    machine: String,
    scope: String,
    service: Joined,
    guard: Guard,
    time: Time,
    account: Option<Arc<Account>>,
    authority: Arc<Authority>,
}
impl Route {
    pub(super) fn login(&self) -> Option<&login::Login> {
        self.account.as_ref()?.native.as_deref()
    }
    pub fn journal(&self) -> Adapter {
        MachineJournal::new(self.service.clone(), self.clone(), self.authority.clone())
    }
    pub fn wake(&self) {
        self.service.wake_dispatch();
    }
}
impl MachineRoute for Route {
    type Time = Time;
    type Guard = Guard;
    fn machine(&self) -> &str {
        &self.machine
    }
    fn policy(&self) -> Option<(ac::Policy, ac::Now)> {
        Some((self.account.as_ref()?.policy.clone(), self.time.now()))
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
            && (!a.admitted
                || !self
                    .authority
                    .state(&self.scope)
                    .map_err(|_| Error::Account)?
                    .holds
                    .is_empty())
            && !self.service.is_denial(r).unwrap_or(false)
        {
            return Err(Error::Busy);
        }
        Ok(self.guard.clone())
    }
    fn admission(&self, r: &Request) -> Result<Admission, Error> {
        let a = self.account.as_ref().ok_or(Error::Account)?;
        let ticket = self
            .service
            .reserve(&r.attempt.session)
            .map_err(|_| Error::Storage)?
            .filter(|t| t.request() == r)
            .ok_or(Error::Unclaimed)?;
        Ok(Admission {
            account: self.scope.clone(),
            provider: a.provider.clone(),
            provider_account_id: a.provider_account_id.clone(),
            place: a.place.clone(),
            login: a.generation().ok_or(Error::Account)?,
            by: ticket.by(),
            groups: None,
            write_ms: a.policy.write_ms,
        })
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

pub(super) fn connect(
    cfg: &Config,
    db: Journal,
    catalog: Arc<pack_host::Catalog>,
    stop: watch::Receiver<bool>,
) -> Result<(Joined, Arc<Machines>, axum::Router)> {
    let time = Time::new();
    let scope = cfg.scope.clone();

    let mut account = cfg.account.clone().filter(|_| !db.needs_review());
    if let Some(a) = &account {
        let pin = catalog.pin(&a.provider)?;
        if !cfg
            .provider_kinds()
            .any(|(d, k)| d == pin.digest() && k == join::ProviderKind::Codex)
        {
            account = None;
        }
    }
    let mut store = db.clone();
    if let Some(a) = &mut account {
        let native = Arc::new(login::Login::open(a, db.clone(), &scope)?);
        store = native.store();
        a.native = Some(native);
    }
    let authority = Arc::new(Authority::new(store, time.clone()));
    if let Some(a) = &mut account {
        let provider = catalog.pin(&a.provider)?;
        ensure!(
            provider.manifest().machine_program.is_some()
                && provider.manifest().version == a.provider_version
                && ["start_worker", "login"].iter().all(|right| provider
                    .manifest()
                    .requested_rights
                    .iter()
                    .any(|s| s == right)),
            "unavailable provider"
        );
        a.policy = a.effective()?;
        authority
            .open(&scope, a.policy.clone(), &[], db.older(&scope)?)
            .map_err(|_| anyhow::anyhow!("account unavailable"))?;
        authority
            .admission(&scope, Some(a.admitted))
            .map_err(|_| anyhow::anyhow!("admission unavailable"))?;
    }
    let account = account.map(Arc::new);
    let guard = Guard { stop: stop.clone() };
    let gate = guard.clone();
    let auth = authority.clone();
    let key = scope.clone();
    let configured = account.clone();
    let logins = account.clone();
    let service = Joined::new(db.clone(), catalog, scope.clone())
        .with_login_generation(move || logins.as_ref()?.generation())
        .with_provider_kinds(cfg.provider_kinds())
        .with_clock(now)
        .hosted()
        .with_admission(move |_| {
            let Some(a) = &configured else {
                return StartGate::Held;
            };
            let Ok(state) = auth.state(&key) else {
                return StartGate::Held;
            };
            if !gate.valid()
                || !a.admitted
                || state.admitted != Some(true)
                || state.owner != ac::Owner::New
                || !state
                    .logins
                    .get(&a.place.machine)
                    .is_some_and(|l| l.usable && Some(l.generation) == a.generation())
            {
                return StartGate::Held;
            }
            if !state.holds.is_empty() {
                return StartGate::AccountHold;
            }
            if state.looping || state.brake_unseen {
                return StartGate::Brake;
            }
            StartGate::Open
        });
    let service = match &cfg.execution {
        Some(target) if !db.needs_review() => service.with_execution(target.clone())?,
        _ => service,
    };
    let route = |id: &str| Route {
        machine: id.into(),
        service: service.clone(),
        scope: scope.clone(),
        account: account.clone().filter(|a| a.place.machine == id),
        time: time.clone(),
        guard: guard.clone(),
        authority: authority.clone(),
    };
    let machines = Machines::new(cfg, db.clone(), stop.clone(), route)?;
    if let Some(a) = &cfg.account {
        ensure!(
            service
                .floor
                .set(machines.link(&a.place.machine).floor_reader())
                .is_ok(),
            "duplicate floor reader"
        );
    }
    let controls = admin::routes(
        cfg,
        machines.clone(),
        route(account.as_ref().map_or("", |a| a.place.machine.as_str())),
    )?;

    if let Some(a) = account {
        let peers = machines.clone();
        let joined = service.clone();
        tokio::spawn(async move {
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
                    || (a.generation().is_some() && link.bind(a.binding(&scope, request)).is_ok())
            };
            let mut stop = stop;
            while joined
                .dispatch_bound(link, stop.clone(), bind)
                .await
                .is_err()
            {
                eprintln!("Machine recovery pending");
                tokio::select! {_=stop.changed()=>break,_=tokio::time::sleep(Duration::from_secs(1))=>{}}
            }
            if authority.close().is_err() {
                eprintln!("account close incomplete")
            }
        });
    }
    Ok((service, machines, controls))
}

#[cfg(test)]
#[path = "../../tests/join/policy.rs"]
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
    let account: Account = serde_json::from_value(
        json!({"policy":settings::policy(),"place":settings::place(),
        "plugin":{},"provider_directory":"/test","provider_policy":"/policy","auth_contract_fingerprint":"contract","admitted":true,"provider":"fixture","provider_account_id":"default",
        "provider_version":"1","provider_generation_digest":"digest","generation":"build","cwd":"/"}),
    )?;
    let time = Time::new();
    let authority = Arc::new(Authority::new(db.clone(), time.clone()));
    authority
        .open(scope, account.effective()?, &[], None)
        .unwrap();
    let (_tx, stop) = watch::channel(false);
    let mut route = Route {
        machine: "node".into(),
        scope: scope.into(),
        service: Joined::new(db.clone(), Arc::default(), scope.into()),
        guard: Guard { stop },
        time,
        account: Some(Arc::new(account)),
        authority,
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
    for hold in holds {
        assert!(
            route
                .authority
                .release(scope, hold.id, ac::By::Program)
                .is_err()
        );
        route
            .authority
            .release(scope, hold.id, ac::By::Person)
            .unwrap();
    }
    assert!(allowed(&route, Action::Start));
    assert!(db.unclaimed(0, 1)?.is_empty());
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
    assert!(!a.effective()?.unlisted_signal_holds);
    Ok(())
}
