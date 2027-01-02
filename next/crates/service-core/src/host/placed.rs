//! One authenticated socket per Machine. Resolve sessions through committed
//! placement before exposing a view, acknowledgement, signal or write guard.
use super::*;
use crate::join::machine_storage as storage;
use actor_contract::{Attempt, Outcome, Page};
use machine_link::{CheckGone, Ledger, PendingReport, Receipt, Source, View};
use machine_wire::{Frame, MachineFrame, WorkerSnapshot};
use std::collections::BTreeMap;
pub(in crate::host) struct Placed {
    pub machine: String,
    pub original: String,
    pub execution: Option<Arc<crate::execution::Network>>,
    pub routes: BTreeMap<String, Route>,
    pub db: Journal,
    pub auth: Arc<Authority>,
    pub shared: Vec<Arc<login::Shared>>,
}
type Lane = MachineJournal<Route>;
impl Placed {
    fn lane(&self, scope: &str) -> Result<Lane, Error> {
        self.routes
            .get(scope)
            .map(Route::journal)
            .ok_or(Error::Untrusted)
    }
    fn lookup(&self, s: &str) -> Result<Option<Lane>, Error> {
        let Some(scope) = Joined::account_of(&self.db, s, &self.original).map_err(storage)? else {
            return Ok(None);
        };
        Ok(self.routes.get(&scope).map(Route::journal))
    }
    fn session(&self, s: &str) -> Result<Lane, Error> {
        self.lookup(s)?.ok_or(Error::Untrusted)
    }
    fn target(&self, b: &Session) -> Result<Lane, Error> {
        let route = self.routes.get(&b.account).ok_or(Error::Untrusted)?;
        let a = route.account.as_ref().ok_or(Error::Account)?;
        if a.provider_account_id != b.launch.provider_account_id
            || a.provider != b.launch.provider
            || !route.service.owns(&b.launch.session_id).map_err(storage)?
        {
            return Err(Error::Untrusted);
        }
        Ok(route.journal())
    }
}
impl Ledger for Placed {
    fn prompt_trace(&self, session: &Session, attempt: &str) -> Option<machine_wire::TraceCarrier> {
        self.routes
            .get(&session.account)?
            .service
            .traces
            .as_ref()?
            .carrier(&session.launch.session_id, attempt)
    }
    fn deepseek_gateway(&self, launch: &StartSession) -> bool {
        let Ok(Some(scope)) = Joined::account_of(&self.db, &launch.session_id, &self.original)
        else {
            return false;
        };
        self.routes.get(&scope).is_some_and(|route| {
            route.account.as_ref().is_some_and(|a| {
                a.gateway_launch(&self.machine, launch, || {
                    route.service.retained_gateway(launch)
                })
            })
        })
    }
    fn independent_subscription(&self, account: &machine_wire::ProviderAccountId) -> bool {
        self.routes.values().any(|route| {
            route.machine == self.machine
                && route
                    .account
                    .as_ref()
                    .is_some_and(|a| a.fresh() && a.browser_id() == account)
        })
    }
    fn one_sign_in(&self, provider: &str, account: &machine_wire::ProviderAccountId) -> bool {
        self.routes
            .values()
            .filter_map(Route::login)
            .any(|login| login.has_account(provider, account))
    }
    fn vaulted(&self, provider: &str, account: &machine_wire::ProviderAccountId) -> bool {
        self.shared
            .iter()
            .any(|one| one.matches_account(provider, account))
    }
    fn observe_subagents(&self, session: &Session) -> bool {
        self.target(session)
            .is_ok_and(|lane| lane.observe_subagents(session))
    }
    fn windows(&self, b: &Session, id: &str, report: &str) {
        if let Some(r) = self.routes.get(&b.account) {
            let prior = r.login().and_then(|l| {
                l.shared_codex()?;
                crate::join::quota::previous_generation(r.service.journal(), l.stands_for()?)
                    .ok()
                    .flatten()
            });
            let pin = b.launch.provider_auth_generation;
            let row = match (r.login(), pin) {
                (Some(login), Some(pin)) => login.observed_for(&b.account, pin),
                (_, pin) => pin.map(|pin| (b.account.clone(), pin)),
            };
            if let Some((scope, login)) = row {
                let _ = r
                    .service
                    .record_windows(b, (&scope, login, prior), id, report, now());
            }
        }
    }
    fn side_result(
        &self,
        session: &str,
        worker: &str,
        id: &str,
        event: &machine_wire::SideEvent,
    ) -> Result<(), Error> {
        Joined::side_result(&self.db, session, worker, id, event).map_err(|_| Error::Storage)
    }
    fn calls_allowed(&self, session: &Session) -> bool {
        self.target(session).is_ok()
            && self
                .routes
                .get(&session.account)
                .is_some_and(|r| r.service.permits_calls(session).unwrap_or(false))
    }
    type Guard = <Lane as Ledger>::Guard;
    type Time = Time;
    type Accounts = Journal;
    fn register_ready(&self, c: machine_link::CheckReady) {
        for r in self.routes.values() {
            r.journal().register_ready(c.clone())
        }
    }
    fn register_check(&self, c: CheckGone) {
        for r in self.routes.values() {
            r.journal().register_check(c.clone())
        }
    }
    fn late(&self, s: &str, w: &str, raw: &str) -> Result<bool, Error> {
        match self.lookup(s)? {
            Some(l) => l.late(s, w, raw),
            None => Joined::is_deleted(&self.db, s).map_err(|_| Error::Storage),
        }
    }
    fn idle_returned(&self, v: &View, refused: Option<&str>) -> Result<(), Error> {
        self.target(&v.binding)?.idle_returned(v, refused)
    }
    fn questions_ended(&self, v: &View, requests: &[String]) -> Result<bool, Error> {
        self.target(&v.binding)?.questions_ended(v, requests)
    }
    fn rolled(&self, v: &View, exit: Option<u64>) -> Result<(), Error> {
        self.target(&v.binding)?.rolled(v, exit)
    }
    fn hibernated(&self, v: &View, last: u64) -> Result<(), Error> {
        self.target(&v.binding)?.hibernated(v, last)
    }
    fn line_closed(&self) -> Result<(), Error> {
        for r in self.routes.values() {
            r.journal().line_closed()?;
        }
        Ok(())
    }
    fn background(&self, binding: &Session, worker: &str, count: Option<u32>) {
        if let Some(route) = self.routes.get(&binding.account) {
            route.journal().background(binding, worker, count);
        }
    }
    fn worker_activity(&self, v: &View, working: bool) -> Result<(), Error> {
        self.target(&v.binding)?.worker_activity(v, working)
    }
    fn inventory(&self, workers: &[WorkerSnapshot]) -> Result<(), Error> {
        for r in self.routes.values() {
            r.journal().inventory(workers)?
        }
        Ok(())
    }
    fn lost_starts(&self) -> Result<Vec<String>, Error> {
        let mut all = Vec::new();
        for r in self.routes.values() {
            all.extend(r.journal().lost_starts()?);
        }
        Ok(all)
    }
    fn idle_ends(&self) -> Result<Vec<(String, String)>, Error> {
        let all = self.routes.values().map(|r| r.journal().idle_ends());
        Ok(all.collect::<Result<Vec<_>, _>>()?.concat())
    }
    fn rejoined(&self, w: &WorkerSnapshot) -> Result<(), Error> {
        self.lookup(&w.session_id)?
            .map_or(Ok(()), |l| l.rejoined(w))
    }
    fn authority(&self) -> Arc<Authority> {
        self.auth.clone()
    }
    fn accounts(&self, m: &str) -> Result<Vec<String>, Error> {
        if m != self.machine {
            return Err(Error::Untrusted);
        }
        Ok(self.routes.keys().cloned().collect())
    }
    fn initial_options(
        &self,
        s: &str,
    ) -> Result<Option<serde_json::Map<String, serde_json::Value>>, Error> {
        self.session(s)?.initial_options(s)
    }
    fn native_fork(&self, s: &str) -> Result<Option<machine_wire::NativeFork>, Error> {
        self.session(s)?.native_fork(s)
    }
    fn before_prompt(
        &self,
        r: &Request,
        v: &View,
    ) -> Result<Option<(Self::Guard, machine_wire::CoreCommand)>, Error> {
        self.target(&v.binding)?.before_prompt(r, v)
    }
    fn admission(&self, r: &Request) -> Result<Admission, Error> {
        self.session(&r.attempt.session)?.admission(r)
    }
    fn preflight(&self, k: &str, a: &ac::Attempt) -> Result<(), Error> {
        self.lane(k)?.preflight(k, a)
    }
    fn plugin_vendor(&self, session: &str) -> Result<Option<machine_link::Vendor>, Error> {
        match self.lookup(session)? {
            Some(l) => l.plugin_vendor(session),
            None => Ok(None),
        }
    }
    fn execution(&self) -> Option<Arc<dyn machine_link::Execution>> {
        self.execution
            .clone()
            .map(|n| n as Arc<dyn machine_link::Execution>)
    }
    fn session_execution(
        &self,
        session: &Session,
    ) -> Result<Option<Arc<dyn machine_link::Execution>>, Error> {
        self.target(session)?.session_execution(session)
    }
    fn place(&self, machine: &str, launch: &mut StartSession) -> Result<(), Error> {
        if machine != self.machine {
            return Err(Error::Untrusted);
        }
        self.session(&launch.session_id)?.place(machine, launch)
    }
    fn refusals(&self, m: &str, f: &MachineFrame) -> Result<Vec<(String, ac::Signal)>, Error> {
        if m != self.machine {
            return Err(Error::Untrusted);
        }
        // Refresh under the link lock, before any subsequent admission.
        if let MachineFrame::Event {
            event:
                machine_wire::MachineEvent::Inventory {
                    workspaces: Some(roots),
                    ..
                },
        } = f
        {
            for route in self.routes.values() {
                route.workspaces(roots);
            }
        }
        let MachineFrame::Runtime { frame } = f else {
            return Ok(Vec::new());
        };
        let id = match frame {
            Frame::WorkerEvent { session_id, .. } => session_id,
            // The lane verifies the exact ensure id and the persisted start.
            Frame::CommandAck {
                session_id,
                command_id,
                accepted: false,
                ..
            } if command_id == &format!("ensure:{session_id}") => session_id,
            Frame::Snapshot { worker } => &worker.session_id,
            Frame::Welcome { workers, .. } => {
                let mut reports = Vec::new();
                for w in workers {
                    if w.state == machine_wire::WorkerState::Crashed
                        // An unreadable one says nothing about its account.
                        && let Some(l) = match self.lookup(&w.session_id) {
                            Err(Error::Conflict) => None,
                            other => other?,
                        }
                    {
                        let snapshot = MachineFrame::Runtime {
                            frame: Frame::Snapshot {
                                worker: Box::new(w.clone()),
                            },
                        };
                        reports.extend(l.refusals(m, &snapshot)?);
                    }
                }
                return Ok(reports);
            }
            _ => return Ok(Vec::new()),
        };
        match self.lookup(id)? {
            Some(l) => l.refusals(m, f),
            None => Ok(Vec::new()),
        }
    }
    fn pending_report(&self) -> Result<Option<PendingReport>, Error> {
        for r in self.routes.values() {
            if let Some(p) = r.journal().pending_report()? {
                return Ok(Some(p));
            }
        }
        Ok(None)
    }
    fn reported(&mut self, p: &PendingReport) -> Result<(), Error> {
        self.lane(&p.0)?.reported(p)
    }
    fn observe(&mut self, v: &View, n: u64) -> Result<(), Error> {
        self.target(&v.binding)?.observe(v, n)
    }
    fn bind(
        &mut self,
        v: &View,
        old: Option<&View>,
        p: Option<PendingReport>,
    ) -> Result<(), Error> {
        self.target(&v.binding)?.bind(v, old, p)
    }
    fn unreadable(&self, s: &str) {
        // Without its registration nobody knows the account. Any one shows it.
        let own = self.lookup(s).ok().flatten();
        if let Some(l) = own.or_else(|| self.routes.values().next().map(Route::journal)) {
            l.unreadable(s);
        }
    }
    fn view(&self, s: &str) -> Result<Option<View>, Error> {
        let Some(l) = self.lookup(s)? else {
            return Ok(None);
        };
        let v = l.view(s)?;
        if let Some(v) = &v {
            self.target(&v.binding)?;
        }
        Ok(v)
    }
    fn receipt(&self, id: &str) -> Result<Option<Receipt>, Error> {
        let Some((scope, _, _)) = self.db.attempt(id).map_err(|_| Error::Storage)? else {
            return Ok(None);
        };
        match self.routes.get(&scope) {
            Some(r) => r.journal().receipt(id),
            None => Ok(None),
        }
    }
    fn unsent(&self, r: &Request) -> Result<Option<(View, machine_link::Hold)>, Error> {
        // All that asks the ledger comes before the hold.
        let Some(seen) = self.view(&r.attempt.session)? else {
            return Ok(None);
        };
        let found = self.target(&seen.binding)?.unsent(r)?;
        Ok(found.filter(|(v, _)| v.binding == seen.binding))
    }
    fn start_for(&self, b: &Session) -> Result<Option<Receipt>, Error> {
        self.target(b)?.start_for(b)
    }
    fn claim(&mut self, r: &Request, v: &View) -> Result<Self::Guard, Error> {
        self.target(&v.binding)?.claim(r, v)
    }
    fn settle(
        &mut self,
        a: &Attempt,
        o: &Outcome,
        proof: &str,
        p: Option<PendingReport>,
    ) -> Result<(), Error> {
        self.session(&a.session)?.settle(a, o, proof, p)
    }
    fn confirm_review(&mut self, a: &Attempt, p: PendingReport) -> Result<(), Error> {
        self.session(&a.session)?.confirm_review(a, p)
    }
    fn keep(&mut self, raw: &str) -> Result<(), Error> {
        // The account journal also clears the matching in-flight indicator.
        if let Ok(MachineFrame::Runtime {
            frame:
                Frame::CommandAck {
                    session_id,
                    accepted: false,
                    ..
                },
        }) = machine_wire::decode_from(machine_wire::FromPeer::Machine, raw)
            && let Some(mut lane) = self.lookup(&session_id)?
        {
            return lane.keep(raw);
        }
        self.db
            .write_with(|tx| {
                if Joined::forgotten(tx, raw)? {
                    return Ok(());
                }
                tx.execute("INSERT INTO link_private VALUES(?)", [raw])?;
                Ok(())
            })
            .map_err(|_| Error::Storage)
    }
    fn duplicate(&self, s: &Source<'_>) -> Result<bool, Error> {
        self.session(s.session)?.duplicate(s)
    }
    fn commit_with(
        &mut self,
        s: Source<'_>,
        prior: &View,
        next: &View,
        a: Option<&Attempt>,
        p: Option<PendingReport>,
    ) -> Result<(), Error> {
        self.target(&prior.binding)?
            .commit_with(s, prior, next, a, p)
    }
    fn page(&self, s: &str, c: &str) -> Result<Page, Error> {
        self.session(s)?.page(s, c)
    }
}
