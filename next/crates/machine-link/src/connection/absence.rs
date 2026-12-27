//! Inventory and elapsed time are meaningful only under the authenticated line lock.
//! Protocol 81 supplies no host boot ID. A worker's optional account unit and
//! a gateway's usage spool identify neither the current host nor its boot.
use super::*;
use std::{collections::BTreeSet, time::Duration};

#[derive(Default)]
pub(super) struct Evidence {
    welcome: Option<Instant>,
    live: BTreeSet<String>,
    stops: BTreeMap<String, (String, Instant, Connection)>,
    opened: Option<Instant>,
}

impl Evidence {
    pub(super) fn inventory(&mut self, at: Instant, workers: &[WorkerSnapshot]) {
        self.welcome = Some(at);
        self.live.clear();
        for w in workers {
            self.snapshot(w);
        }
    }
    pub(super) fn snapshot(&mut self, w: &WorkerSnapshot) {
        if wire::live(w) {
            self.seen(&w.session_id);
        }
    }
    pub(super) fn seen(&mut self, id: &str) {
        if self.live.len() >= 64 {
            self.welcome = None;
        } else {
            self.live.insert(id.into());
        }
    }
    pub(super) fn acknowledged(&mut self, session: &str, id: &str, now: Instant, line: Connection) {
        self.stops.insert(session.into(), (id.into(), now, line));
    }
    fn permits(&self, session: &str, id: &str, now: Instant, line: Connection) -> bool {
        let Some(at) = self.welcome else { return false };
        if self.live.contains(session)
            || now.saturating_duration_since(at) >= Duration::from_secs(30)
        {
            return false;
        }
        let since = match self.stops.get(session) {
            Some((stop, time, conn)) if stop == id && *conn != line => *time,
            Some(_) => return false,
            // Reopening loses the monotonic timestamp. A durable ACK is
            // still mandatory in the Journal. Wait a full interval again.
            None => self.opened.unwrap_or(now),
        };
        now.saturating_duration_since(since) >= Duration::from_secs(60)
    }
}

impl<L: Ledger + 'static> Link<L> {
    pub(super) fn register(&self, i: &mut Inner<L>) {
        let weak = Arc::downgrade(&self.0);
        i.evidence.opened.get_or_insert_with(|| (i.clock)());
        i.ledger
            .register_check(Arc::new(move |session, id, commit| {
                let Some(shared) = weak.upgrade() else {
                    return false;
                };
                shared
                    .with(|inner| {
                        if inner.phase != Phase::Online
                            || inner.pending.is_some()
                            || !inner.evidence.permits(
                                session,
                                id,
                                (inner.clock)(),
                                inner.connection,
                            )
                        {
                            return Ok(false);
                        }
                        if !commit() {
                            return Ok(false);
                        }
                        inner.retry_reports()?;
                        Ok(true)
                    })
                    .unwrap_or(false)
            }));
    }
}
