//! A pass of the dispatcher goes over every session of its account. What is
//! wrong with one of them stays with that one: it is shown there and counted
//! in the health answer, and the pass goes on with all others.
use super::*;
use std::collections::BTreeSet;

/// What failed in the last pass of this account, by session, and which step
/// failed as a whole. Only in memory: the next pass finds it again.
#[derive(Default)]
pub(super) struct Apart {
    sessions: BTreeMap<String, BTreeMap<&'static str, u64>>,
    steps: BTreeMap<&'static str, u64>,
    pass: u64,
    /// Could not be sent in this pass. The mark itself is in the ledger.
    unsent: BTreeSet<String>,
    /// Every record was read once.
    checked: bool,
}

pub(super) type Faults = Arc<aside::Mutex<Apart>>;

/// The record of a session cannot be read while the Machine reports about it.
const LINE: &str = "line";
pub(super) const SCHEDULE: &str = "automation:";

/// Names a session in the public health answer without telling its ID.
fn mark(session: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(session.as_bytes());
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// Who asked for it, as it was stored.
pub(super) fn read_principal(bytes: &[u8]) -> Result<Principal> {
    Ok(serde_json::from_slice(bytes)?)
}

impl Joined {
    /// Whether this account has the session. One whose record cannot be read
    /// belongs to nobody in this pass.
    pub(super) fn mine(&self, session: &str, step: &'static str) -> bool {
        self.apart(session, step, self.owns(session))
            .unwrap_or(false)
    }

    /// The result of one step for one session, or its fault kept apart.
    pub(super) fn apart<T>(&self, session: &str, step: &'static str, done: Result<T>) -> Option<T> {
        let error = match done {
            Ok(value) => return Some(value),
            Err(error) => error,
        };
        let new = {
            let mut faults = self.faults.lock().unwrap();
            let pass = faults.pass;
            faults
                .sessions
                .entry(session.into())
                .or_default()
                .insert(step, pass)
                .is_none()
        };
        if new {
            // Only the kind of the fault. Its words may quote a row. A release
            // reads these lines, see next/release/kit/faults.py.
            let kind = if error.is::<rusqlite::Error>() {
                "storage"
            } else if error.is::<serde_json::Error>() {
                "unreadable"
            } else {
                "refused"
            };
            eprintln!("Dispatch left {session} out at {step}: {kind}");
            self.tell(session);
        }
        None
    }

    /// A schedule is kept apart too, under a name that no session has.
    fn tell(&self, session: &str) {
        if !session.starts_with(SCHEDULE) {
            self.changed(session);
        }
    }

    /// Whether the own record of this session cannot be read.
    pub(super) fn unreadable(&self, session: &str) -> bool {
        self.record(session)
            .is_err_and(|e| e.is::<serde_json::Error>())
    }

    fn record(&self, session: &str) -> Result<()> {
        self.db.read_with(|tx| {
            Self::registration_in(tx, session)?;
            machine::view(tx, session)?;
            Ok(())
        })
    }

    /// The line had to refuse what a Machine told of this session. No step of
    /// a pass needs to meet that, so it stays until the record can be read.
    pub(crate) fn refused_by_line(&self, session: &str) {
        self.apart(session, LINE, self.record(session));
    }

    fn look_at_lines(&self) {
        let sessions: Vec<String> = {
            let faults = self.faults.lock().unwrap();
            let of = faults.sessions.iter();
            of.filter(|(_, steps)| steps.contains_key(LINE))
                .map(|(session, _)| session.clone())
                .collect()
        };
        for session in sessions {
            let broken = self.record(&session).is_err();
            let mut faults = self.faults.lock().unwrap();
            let pass = faults.pass;
            let Some(steps) = faults.sessions.get_mut(&session) else {
                continue;
            };
            if broken {
                steps.insert(LINE, pass);
                continue;
            }
            steps.remove(LINE);
            if steps.is_empty() {
                faults.sessions.remove(&session);
            }
            drop(faults);
            self.changed(&session);
        }
    }

    /// A step that failed as a whole does not take the later ones with it.
    pub(super) fn whole<T>(&self, step: &'static str, done: &Result<T>) {
        let mut faults = self.faults.lock().unwrap();
        let pass = faults.pass;
        if done.is_err() && faults.steps.insert(step, pass).is_none() {
            eprintln!("Dispatch could not finish {step}");
        }
    }

    pub(super) fn begin_pass(&self) {
        let mut faults = self.faults.lock().unwrap();
        faults.pass += 1;
        faults.unsent.clear();
    }

    pub(super) fn fails_now(&self, session: &str) {
        self.faults.lock().unwrap().unsent.insert(session.into());
    }

    pub(super) fn failed_now(&self, session: &str) -> bool {
        self.faults.lock().unwrap().unsent.contains(session)
    }

    /// What this pass did not meet again is over.
    pub(super) fn end_pass(&self) {
        self.look_at_lines();
        let healed: Vec<String> = {
            let mut faults = self.faults.lock().unwrap();
            let pass = faults.pass;
            faults.steps.retain(|_, seen| *seen == pass);
            let mut healed = Vec::new();
            faults.sessions.retain(|session, steps| {
                steps.retain(|_, seen| *seen == pass);
                let stays = !steps.is_empty();
                if !stays {
                    healed.push(session.clone());
                }
                stays
            });
            healed
        };
        for session in healed {
            self.tell(&session);
        }
    }

    pub(super) fn left_out(&self, session: &str) -> bool {
        self.faults.lock().unwrap().sessions.contains_key(session)
    }

    /// A new version may not read the record of a session at rest, and no pass
    /// has anything to do with that one. So all are read once after the start,
    /// and then a few at a time. This belongs to the service of all accounts.
    pub(crate) async fn look_at_records(self, mut stop: tokio::sync::watch::Receiver<bool>) {
        let mut after = String::new();
        loop {
            let (service, from) = (self.clone(), after.clone());
            let look = move || {
                if service.db.needs_review() {
                    return Ok(None);
                }
                service.begin_pass();
                let next = service.look_at_some(&from);
                service.end_pass();
                next.map(Some)
            };
            let mut soon = false;
            // After an error the same ones are tried again.
            if let Ok(Ok(Some(next))) = tokio::task::spawn_blocking(look).await {
                let mut faults = self.faults.lock().unwrap();
                faults.checked |= next.is_empty();
                soon = !faults.checked;
                after = next;
            }
            let pause = std::time::Duration::from_millis(if soon { 20 } else { 1000 });
            tokio::select! {
                _ = stop.changed() => return,
                _ = tokio::time::sleep(pause) => {},
            }
        }
    }

    /// The next few after this one, in the order of their names. The answer is
    /// the last of them, or nothing after the end.
    fn look_at_some(&self, after: &str) -> Result<String> {
        const SOME: usize = 32;
        const LATER: usize = 4;
        let checked = self.faults.lock().unwrap().checked;
        let most = if checked { LATER } else { SOME };
        let names: Vec<String> = self.db.read_with(|tx| {
            let mut rows = tx.prepare_cached(
                "SELECT session FROM service_sessions WHERE session>? ORDER BY session LIMIT ?",
            )?;
            let names = rows.query_map((after, most), |r| r.get(0))?;
            Ok(names.collect::<Result<_, _>>()?)
        })?;
        for session in &names {
            self.apart(session, LINE, self.record(session));
        }
        let full = names.len() == most;
        Ok(names
            .into_iter()
            .last()
            .filter(|_| full)
            .unwrap_or_default())
    }

    /// Whether every record was read once since the start.
    pub(crate) fn records_checked(&self) -> bool {
        self.faults.lock().unwrap().checked
    }

    /// For the health answer, so only from memory: the sessions that were left
    /// out, the steps that failed, and those of them that failed for a whole
    /// account, with a mark for each account. Nothing while all is well.
    pub(crate) fn dispatch_faults(&self) -> Option<Value> {
        let (mut sessions, mut steps) = (BTreeSet::new(), BTreeSet::new());
        let (mut whole, mut stopped) = (BTreeSet::new(), BTreeSet::new());
        for service in self.members.values().map(|(_, s)| s).chain([self]) {
            let faults = service.faults.lock().unwrap();
            whole.extend(faults.steps.keys().copied());
            let account = mark(&service.scope);
            stopped.extend(faults.steps.keys().map(|step| format!("{account}:{step}")));
            for (session, of) in &faults.sessions {
                sessions.insert(mark(session));
                steps.extend(of.keys().copied());
            }
        }
        steps.extend(&whole);
        (!steps.is_empty()).then(|| {
            json!({"sessions":sessions.len(),"steps":steps,"marks":sessions,
                "whole":whole,"stopped":stopped})
        })
    }
}
