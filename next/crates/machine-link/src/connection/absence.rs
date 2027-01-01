//! Inventory and elapsed time are meaningful only under the authenticated line lock.
//! Protocol 81 supplies no host boot ID. A worker's optional account unit and
//! a gateway's usage spool identify neither the current host nor its boot.
use super::*;
use crate::InventoryCheck::{Finished, Waiting};
use account_authority::Reported;
use std::{collections::BTreeSet, time::Duration};

#[derive(Default)]
pub(super) struct Evidence {
    welcome: Option<Instant>,
    live: BTreeSet<String>,
    stops: BTreeMap<String, (String, Instant, Connection)>,
    detached: BTreeMap<String, (String, Connection)>,
    opened: Option<Instant>,
    /// Launches the Machine still works on.
    launching: BTreeSet<String>,
    /// Its last word about a session that has no worker.
    spoke: BTreeMap<String, Instant>,
}

/// A worker that outlived a restart of its Machine reports within this time.
const SETTLE: Duration = Duration::from_secs(60);

impl Evidence {
    pub(super) fn inventory(&mut self, at: Instant, workers: &[WorkerSnapshot]) {
        self.welcome = Some(at);
        self.live.clear();
        self.detached.clear();
        self.launching.clear();
        self.spoke.clear();
        for w in workers {
            self.snapshot(w);
        }
    }
    pub(super) fn placeholder(&mut self, w: &WorkerSnapshot, now: Instant) {
        use machine_wire::WorkerState::{Crashed, Exited};
        if matches!(w.state, Crashed | Exited) {
            self.answered(&w.session_id, now);
        } else {
            self.launching.insert(w.session_id.clone());
        }
    }
    pub(super) fn answered(&mut self, id: &str, now: Instant) {
        self.launching.remove(id);
        self.spoke.insert(id.to_owned(), now);
    }
    /// This line listed every worker, and for the whole time since then, and
    /// since the last word about this session, none of them was its own.
    fn absent(&self, id: &str, now: Instant) -> bool {
        let Some(listed) = self.welcome else {
            return false;
        };
        let since = self.spoke.get(id).map_or(listed, |at| listed.max(*at));
        now.saturating_duration_since(since) >= SETTLE
            && !self.live.contains(id)
            && !self.launching.contains(id)
    }
    pub(super) fn snapshot(&mut self, w: &WorkerSnapshot) {
        if wire::live(w) {
            self.seen(&w.session_id);
        }
    }
    pub(super) fn ended(&mut self, id: &str) {
        self.live.remove(id);
    }
    pub(super) fn detached(&mut self, id: &str, command: &str, line: Connection, now: Instant) {
        self.live.remove(id);
        self.spoke.insert(id.to_owned(), now);
        self.detached
            .insert(id.to_owned(), (command.to_owned(), line));
    }
    pub(super) fn seen(&mut self, id: &str) {
        self.detached.remove(id);
        if self.live.len() >= super::MAX_WORKERS && !self.live.contains(id) {
            self.welcome = None;
        } else {
            self.live.insert(id.into());
        }
    }
    pub(super) fn acknowledged(&mut self, session: &str, id: &str, now: Instant, line: Connection) {
        self.stops.insert(session.into(), (id.into(), now, line));
    }
    fn elapsed(&self, session: &str, id: &str, now: Instant) -> bool {
        let since = match self.stops.get(session) {
            Some((stop, time, _)) if stop == id => *time,
            Some(_) => return false,
            None => self.opened.unwrap_or(now),
        };
        now.saturating_duration_since(since) >= Duration::from_secs(60)
    }
    fn fresh(&self, session: &str, now: Instant, line: Connection) -> bool {
        self.welcome
            .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(30))
            && self
                .stops
                .get(session)
                .is_none_or(|(_, _, conn)| *conn != line)
    }
}

impl<L: Ledger> Inner<L> {
    /// A launch without a worker is over. Its prompt was never written,
    /// because only a bound worker gets one. So the start is settled as not
    /// done and the prompt waits for the next one. A bound worker that is gone
    /// for as long ends its run, as in the old Matrix. Runs on a heartbeat,
    /// which is the proof that the Machine is there now.
    pub(super) fn settle_absent(&mut self) -> Result<(), Error> {
        let now = (self.clock)();
        for id in self.ledger.lost_starts()? {
            // `starts` and `starting` know a start only from its last byte on.
            if self.pending.as_ref() == Some(&id)
                || self.starts.contains_key(&id)
                || self.starting.contains(&id)
                || self.workers.contains_key(&id)
                || !self.evidence.absent(&id, now)
            {
                continue;
            }
            let settled = self.settle_lost(&id);
            self.session_result(&id, settled)?;
        }
        self.retry_reports()
    }

    fn settle_lost(&mut self, id: &str) -> Result<(), Error> {
        let Some(v) = self.ledger.view(id)? else {
            return Ok(());
        };
        let Some(start) = self.ledger.start_for(&v.binding)? else {
            return Ok(());
        };
        let a = &start.request.attempt;
        // A late worker got no prompt either. Its start is settled already.
        let gone = v.unreachable && matches!(start.outcome, Outcome::NotWritten(_));
        let lost = v.binding.worker.is_none() && matches!(start.outcome, Outcome::Unknown(_));
        if v.unreachable && v.binding.worker.is_some() && !gone && !v.exited && !v.worker_fault {
            return self.ledger.lose(&v);
        }
        if !(gone || lost)
            || v.exited
            || v.worker_fault
            || v.ready.is_some()
            || start.reviewed
            || start.worker.is_some()
        {
            return Ok(());
        }
        self.ledger.settle(
            a,
            &super::delivery::not_written(&a.attempt_id),
            "no worker",
            Some(Self::report(&v, a, Reported::NotWritten)),
        )
    }
}

impl<L: Ledger + 'static> Link<L> {
    pub(super) fn register(&self, i: &mut Inner<L>) {
        let line = Arc::downgrade(&self.0);
        i.ledger.register_ready(Arc::new(move |s| {
            let Some(shared) = line.upgrade() else {
                return false;
            };
            shared
                .with(|inner| {
                    if inner.phase != Phase::Online || inner.silent((inner.clock)()) {
                        return Ok(false);
                    }
                    let Some(s) = s else { return Ok(true) };
                    let Some(w) = inner.workers.get(s) else {
                        return Ok(false);
                    };
                    let Some(v) = inner.ledger.view(s)? else {
                        return Ok(false);
                    };
                    Ok(v.ready.is_some()
                        && !v.exited
                        && !v.crashed
                        && !v.unreachable
                        && !v.worker_fault
                        && v.accepts(w)
                        && !w.drain_requested
                        && w.uncertain_effect.is_none()
                        && w.state == machine_wire::WorkerState::Running
                        && w.pending_prompt_count == 0
                        && w.current_turn_id.is_none())
                })
                .unwrap_or(false)
        }));
        let weak = Arc::downgrade(&self.0);
        i.evidence.opened.get_or_insert_with(|| (i.clock)());
        i.ledger
            .register_check(Arc::new(move |session, id, first, decide| {
                let Some(shared) = weak.upgrade() else {
                    return Finished;
                };
                shared
                    .with(|inner| {
                        if inner.phase != Phase::Online {
                            return Ok(if first { Finished } else { Waiting });
                        }
                        let now = (inner.clock)();
                        if inner.pending.is_some() || !inner.evidence.elapsed(session, id, now) {
                            return Ok(Finished);
                        }
                        // A drain reply is a direct observation on this line. A later
                        // sighting or a new line invalidates it. The elapsed check still applies.
                        let detached = inner
                            .evidence
                            .detached
                            .get(session)
                            .is_some_and(|(stop, line)| stop == id && *line == inner.connection);
                        if !detached && !inner.evidence.fresh(session, now, inner.connection) {
                            if first && decide(false) {
                                inner.close()?;
                                return Ok(Waiting);
                            }
                            return Ok(Finished);
                        }
                        if !inner.evidence.live.contains(session) && decide(true) {
                            inner.retry_reports()?;
                        }
                        Ok(Finished)
                    })
                    .unwrap_or(Finished)
            }));
    }
}
