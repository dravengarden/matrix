//! A service scope has one native placement. No implicit account or handover.
use super::{Config, machine::Machines, now};
use crate::join::{self, Joined, MachineJournal, MachineRoute, StartGate};
use account_authority::{self as ac, Clock};
use anyhow::{Context, Result, ensure};
use ledger::Journal;
use machine_link::{Action, Admission, Error, Gate, Ledger, Request, Session};
use machine_wire::{MachineFrame, StartSession, WorkerSnapshot};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::watch;

#[derive(serde::Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Account {
    policy: ac::Policy,
    plugin: ac::Extra,
    place: ac::Place,
    login: u64,
    admitted: bool,
    provider: String,
    provider_account_id: machine_wire::ProviderAccountId,
    provider_version: String,
    provider_generation_digest: String,
    generation: String,
    cwd: String,
}
impl Account {
    fn effective(&self) -> Result<ac::Policy> {
        join::account_policy(
            self.policy.clone(),
            &self.plugin,
            Some(join::PrivatePlacement {
                places: self.policy.places.clone(),
                own_login_allowed: self.policy.own_login_allowed,
            }),
        )
        .map_err(anyhow::Error::msg)
    }
    pub fn validate(&self, cfg: &Config) -> Result<()> {
        ensure!(
            cfg.machines.len() == 1
                && cfg.machines.contains_key(&self.place.machine)
                && self.effective()?.places.contains(&self.place)
                && self.login > 0
                && !self.provider.trim().is_empty()
                && !self.provider_version.trim().is_empty()
                && !self.provider_generation_digest.trim().is_empty()
                && !self.generation.trim().is_empty()
                && std::path::Path::new(&self.cwd).is_absolute(),
            "invalid account placement"
        );
        Ok(())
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
                provider_auth_generation: Some(self.login),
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
    paused: Arc<AtomicBool>,
}
impl Gate for Guard {
    fn valid(&self) -> bool {
        !*self.stop.borrow() && !self.paused.load(Ordering::Acquire)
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
    pub fn journal(&self) -> Adapter {
        MachineJournal::new(self.service.clone(), self.clone(), self.authority.clone())
    }
    pub fn wake(&self) {
        self.service.wake();
    }
    // A snapshot selects an epoch for replay. Only the committed Ready event
    // proves a start. A foreign launch cannot provide that proof.
    pub fn observe(
        &self,
        link: &machine_link::Link<Adapter>,
        worker: &WorkerSnapshot,
    ) -> Result<(), Error> {
        let journal = self.journal();
        let Some(mut view) = journal.view(&worker.session_id)? else {
            return Ok(());
        };
        if view.binding.worker.is_some() || view.exited {
            return Ok(());
        }
        let Some(start) = journal.start_for(&view.binding)? else {
            return Ok(());
        };
        if start.reviewed || matches!(start.outcome, actor_contract::Outcome::NotWritten(_)) {
            return Ok(());
        }
        view.binding.worker = Some(worker.worker_epoch.clone());
        if !view.accepts(worker) || worker.launch.as_ref() != Some(&view.binding.launch) {
            return Err(Error::Stale);
        }
        link.bind(view.binding)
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
        if !self.guard.valid()
            || (!a.admitted && r.action != Action::Cancel)
            || self.service.provider_id(&r.attempt.session).as_ref().ok() != Some(&a.provider)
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
            login: a.login,
            by: ticket.by(),
            groups: None,
            write_ms: a.policy.write_ms,
        })
    }
    fn refusal(&self, f: &MachineFrame) -> Result<Option<ac::Signal>, Error> {
        let Some(a) = &self.account else {
            return Ok(None);
        };
        let Some(refusal) = join::account_refusal(
            &self.journal(),
            &self.scope,
            &a.place.machine,
            &self.machine,
            f,
        )?
        else {
            return Ok(None);
        };
        if refusal.stop_workers {
            self.guard.paused.store(true, Ordering::Release);
        }
        Ok(Some(refusal.signal))
    }
}

pub(super) fn connect(
    cfg: &Config,
    db: Journal,
    catalog: Arc<pack_host::Catalog>,
    stop: watch::Receiver<bool>,
) -> Result<(Joined, Arc<Machines>)> {
    let time = Time::new();
    let authority = Arc::new(Authority::new(db.clone(), time.clone()));
    let scope = cfg.scope.clone();
    let mut account = cfg.account.clone().filter(|_| !db.needs_review());
    if let Some(a) = &mut account {
        let provider = catalog.pin(&a.provider)?;
        ensure!(
            provider.manifest().machine_program.is_some()
                && provider.manifest().version == a.provider_version,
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
    let guard = Guard {
        stop: stop.clone(),
        paused: Arc::default(),
    };
    let gate = guard.clone();
    let auth = authority.clone();
    let key = scope.clone();
    let configured = account.clone();
    let service = Joined::new(db.clone(), catalog, scope.clone())
        .with_clock(now)
        .with_admission(move |_| {
            let Some(a) = &configured else {
                return StartGate::Held;
            };
            let Ok(state) = auth.state(&key) else {
                return StartGate::Held;
            };
            if !gate.valid()
                || !a.admitted
                || state.owner != ac::Owner::New
                || !state.holds.is_empty()
                || !state
                    .logins
                    .get(&a.place.machine)
                    .is_some_and(|l| l.usable && l.generation == a.login)
            {
                return StartGate::Held;
            }
            if state.looping || state.brake_unseen {
                return StartGate::Brake;
            }
            StartGate::Open
        });
    let machines = Machines::new(cfg, db.clone(), stop.clone(), |id| Route {
        machine: id.into(),
        service: service.clone(),
        scope: scope.clone(),
        account: account.clone(),
        time: time.clone(),
        guard: guard.clone(),
        authority: authority.clone(),
    })?;
    if let Some(a) = account {
        let peers = machines.clone();
        let joined = service.clone();
        tokio::spawn(async move {
            let mut stop = stop;
            let mut tick = tokio::time::interval(Duration::from_millis(500));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {biased;
                    _=stop.changed()=>break,
                    _=tick.tick()=>{},
                    _=joined.wait_pending()=>{},
                }
                if db.needs_review() {
                    continue;
                }
                if joined.recover(now()).await.is_err() {
                    eprintln!("session recovery pending");
                    continue;
                }
                joined.recovered();
                let Ok(sessions) = joined.pending_sessions() else {
                    continue;
                };
                if let Some(link) = peers.online(&a.place.machine) {
                    for id in sessions {
                        if !guard.valid() {
                            break;
                        }
                        if dispatch(&joined, &id, &a, &scope, link).await.is_err() {
                            eprintln!("Machine dispatch pending")
                        }
                    }
                }
            }
            if authority.close().is_err() {
                eprintln!("account close incomplete")
            }
        });
    }
    Ok((service, machines))
}
async fn dispatch(
    service: &Joined,
    id: &str,
    a: &Account,
    scope: &str,
    link: &machine_link::Link<Adapter>,
) -> Result<()> {
    let Some(ticket) = service.reserve(id)? else {
        return Ok(());
    };
    if service.provider_id(id)? != a.provider {
        return Ok(());
    }
    if ticket.request().action == Action::Start {
        link.bind(a.binding(scope, ticket.request()))
            .ok()
            .context("binding refused")?;
    }
    let outcome = ticket.send(link).await?;
    if !matches!(outcome, actor_contract::Outcome::NotWritten(ref n) if n.proof.starts_with("waiting-"))
    {
        service.wake();
    }
    Ok(())
}
