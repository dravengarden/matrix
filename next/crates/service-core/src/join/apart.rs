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
}

pub(super) type Faults = Arc<aside::Mutex<Apart>>;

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
            // Only whether the storage answered. Its words may quote a row.
            let storage = error.downcast_ref::<rusqlite::Error>().is_some();
            eprintln!("Dispatch left {session} out at {step}, storage error: {storage}");
            self.changed(session);
        }
        None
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
            self.changed(&session);
        }
    }

    pub(super) fn left_out(&self, session: &str) -> bool {
        self.faults.lock().unwrap().sessions.contains_key(session)
    }

    /// For the health answer: how many sessions were left out, and the steps
    /// that failed. Nothing while all is well.
    pub(crate) fn dispatch_faults(&self) -> Option<Value> {
        let (mut sessions, mut steps) = (BTreeSet::new(), BTreeSet::new());
        for service in self.members.values().map(|(_, s)| s).chain([self]) {
            let faults = service.faults.lock().unwrap();
            steps.extend(faults.steps.keys().copied());
            for (session, of) in &faults.sessions {
                sessions.insert(session.clone());
                steps.extend(of.keys().copied());
            }
        }
        (!steps.is_empty()).then(|| json!({"sessions":sessions.len(),"steps":steps}))
    }
}
