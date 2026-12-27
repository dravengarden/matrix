//! One authenticated socket per Machine. Resolve sessions through committed
//! placement before exposing a view, acknowledgement, signal or write guard.
use super::*;
use actor_contract::{Attempt, Outcome, Page};
use machine_link::{CheckGone, Ledger, PendingReport, Receipt, Source, View};
use machine_wire::{Frame, MachineFrame, WorkerSnapshot};
use std::collections::BTreeMap;
pub(in crate::host) struct Placed {
    pub machine: String,
    pub routes: BTreeMap<String, Route>,
    pub db: Journal,
    pub auth: Arc<Authority>,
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
        let Some(scope) = Joined::account_of(&self.db, s).map_err(|_| Error::Storage)? else {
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
            || !route
                .service
                .owns(&b.launch.session_id)
                .map_err(|_| Error::Storage)?
        {
            return Err(Error::Untrusted);
        }
        Ok(route.journal())
    }
}
impl Ledger for Placed {
    type Guard = Guard;
    type Time = Time;
    type Accounts = Journal;
    fn register_check(&self, c: CheckGone) {
        for r in self.routes.values() {
            r.journal().register_check(c.clone())
        }
    }
    fn late(&self, s: &str, w: &str, raw: &str) -> Result<bool, Error> {
        match self.lookup(s)? {
            Some(l) => l.late(s, w, raw),
            None => Ok(false),
        }
    }
    fn hibernated(&self, v: &View, last: u64) -> Result<(), Error> {
        self.target(&v.binding)?.hibernated(v, last)
    }
    fn inventory(&self, workers: &[WorkerSnapshot]) -> Result<(), Error> {
        for r in self.routes.values() {
            r.journal().inventory(workers)?
        }
        Ok(())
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
    fn admission(&self, r: &Request) -> Result<Admission, Error> {
        self.session(&r.attempt.session)?.admission(r)
    }
    fn preflight(&self, k: &str, a: &ac::Attempt) -> Result<(), Error> {
        self.lane(k)?.preflight(k, a)
    }
    fn refusal(&self, m: &str, f: &MachineFrame) -> Result<Option<(String, ac::Signal)>, Error> {
        if let MachineFrame::Runtime {
            frame: Frame::WorkerEvent { session_id, .. },
        } = f
            && let Some(l) = self.lookup(session_id)?
        {
            return l.refusal(m, f);
        }
        Ok(None)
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
    fn start_for(&self, b: &Session) -> Result<Option<Receipt>, Error> {
        self.target(b)?.start_for(b)
    }
    fn claim(&mut self, r: &Request, v: &View) -> Result<Guard, Error> {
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
        self.db
            .write_with(|tx| {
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
