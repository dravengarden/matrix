//! Pure proposals for a single checked snapshot. The owner supplies identity
//! and account evidence again inside the eventual joined commit. These values
//! cannot open either store or perform an action.
#![allow(dead_code)] // Joined by the state owner after the storage contract.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    Binding, COLUMNS, Change, Login, Outcome, Release, SETTINGS, Stored, Target, may_stop,
    rows::Native,
    workers::{Epoch, Fit, Seen, Workers},
};
use crate::session_commits::{Fence, Launch, Operated, Operation, Report};
use serde_json::Value;

mod ingest;
mod operations;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Account {
    Default,
    Named(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Placement {
    machine: String,
    provider: String,
    account: Account,
    execution: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Agent {
    placement: Placement,
    // Historical root. For the active agent use the binding exclusively.
    retired_root: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    session: String,
    incarnation: i64,
    owner: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Gate {
    identity: Identity,
    placement: Placement,
    agent: i64,
    login: Login,
    // Supplied by the checked account, lease and Machine owners.
    allowed: bool,
}

impl Gate {
    fn admits(&self, state: &Snapshot) -> bool {
        let binding = &state.stored.binding;
        self.allowed
            && self.identity == state.identity
            && self.agent == binding.agent_no
            && state.agents.get(&self.agent).is_some_and(|agent| {
                agent.placement == self.placement && self.placement.execution == binding.execution
            })
            && match (&self.placement.account, self.login) {
                (Account::Default, Login::Default) => true,
                (Account::Named(id), Login::Generation(Some(generation))) => {
                    !id.is_empty() && binding.auth_generation == Some(generation)
                }
                _ => false,
            }
    }
}

// SQL NULL or absence is None. A present JSON null is Some(Value::Null).
type Fields = BTreeMap<&'static str, Option<Value>>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Image {
    columns: Fields,
    retained: Fields,
    revision: i64,
    agent: i64,
}

fn fields<const N: usize>(names: &[&'static str], values: [Option<Value>; N]) -> Fields {
    assert_eq!(names.len(), N);
    names.iter().copied().zip(values).collect()
}

impl Image {
    fn capture(stored: &Stored) -> Self {
        let b = &stored.binding;
        let text = |s: &Option<String>| s.clone().map(Value::String);
        Self {
            revision: stored.revision,
            agent: b.agent_no,
            columns: fields(
                COLUMNS,
                [
                    text(&b.release.version),
                    text(&b.release.digest),
                    b.release.behavior.clone(),
                    b.auth_generation.map(Value::from),
                    b.execution.clone(),
                    Some(b.cwd.clone().into()),
                    text(&b.native_id),
                    b.colocated_failure.clone(),
                    text(&b.colocated_request),
                ],
            ),
            retained: fields(
                SETTINGS,
                [
                    b.cleared_natives.clone(),
                    b.reload_rollback.clone(),
                    b.auth_recovery.clone(),
                    b.update_when_idle.clone(),
                    b.mcp.clone(),
                ],
            ),
        }
    }

    fn decode(&self) -> Option<Stored> {
        if self.columns.len() != COLUMNS.len()
            || self.retained.len() != SETTINGS.len()
            || self.revision < 1
            || self.agent < 1
        {
            return None;
        }
        let column = |i: usize| self.columns.get(COLUMNS[i]).cloned();
        let text = |i: usize| match column(i)? {
            Some(Value::String(s)) => Some(Some(s)),
            None => Some(None),
            _ => None,
        };
        let retained = |i: usize| self.retained.get(SETTINGS[i]).cloned();
        Some(Stored {
            revision: self.revision,
            binding: Binding {
                agent_no: self.agent,
                release: Release {
                    version: text(0)?,
                    digest: text(1)?,
                    behavior: column(2)?,
                },
                auth_generation: match column(3)? {
                    Some(value) => Some(value.as_i64()?),
                    None => None,
                },
                execution: column(4)?,
                cwd: text(5)??,
                native_id: text(6)?,
                colocated_failure: column(7)?,
                colocated_request: text(8)?,
                cleared_natives: retained(0)?,
                reload_rollback: retained(1)?,
                auth_recovery: retained(2)?,
                update_when_idle: retained(3)?,
                mcp: retained(4)?,
            },
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Start {
    placement: Placement,
    launch: Launch,
    changed_at_ms: i64,
}

impl Start {
    fn fits(&self, state: &Snapshot) -> bool {
        let b = &state.stored.binding;
        self.launch.agent_no == b.agent_no
            && self.launch.version == b.release.version
            && self.launch.digest == b.release.digest
            && self.launch.cwd == b.cwd
            && self.placement.execution == b.execution
            && state
                .agents
                .get(&b.agent_no)
                .is_some_and(|a| a.placement == self.placement)
            && match (&self.placement.account, self.launch.login) {
                (Account::Default, Login::Default) => true,
                (Account::Named(_), Login::Generation(Some(n))) => Some(n) == b.auth_generation,
                _ => false,
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    identity: Identity,
    stored: Stored,
    agents: BTreeMap<i64, Agent>,
    natives: BTreeMap<String, Native>,
    workers: Workers,
    starts: BTreeMap<String, Start>,
    history: BTreeMap<String, operations::Receipt>,
    last: Option<String>,
    ingest: ingest::Journal,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Publication {
    machine: String,
    agent: i64,
    native: String,
}

// The integration guard must exclude claims over the entire set, including
// released IDs and retired roots, before applying the proposal.
impl Snapshot {
    fn publications(&self) -> Option<BTreeSet<Publication>> {
        let mut all = BTreeSet::new();
        let mut include = |agent, id: &str| {
            let placement = &self.agents.get(&agent)?.placement;
            if id.is_empty() || placement.machine.is_empty() {
                return None;
            }
            all.insert(Publication {
                machine: placement.machine.clone(),
                agent,
                native: id.to_owned(),
            });
            Some(())
        };
        let b = &self.stored.binding;
        self.agents.get(&b.agent_no)?;
        for (&agent, evidence) in &self.agents {
            if agent != b.agent_no
                && let Some(id) = &evidence.retired_root
            {
                include(agent, id)?;
            }
        }
        if let Some(id) = &b.native_id {
            include(b.agent_no, id)?;
        }
        for (id, native) in &self.natives {
            if *id != native.id {
                return None;
            }
            include(native.agent_no, id)?;
        }
        Some(all)
    }

    fn track(&mut self, next: Option<&str>, now: i64) -> bool {
        let binding = &self.stored.binding;
        for (id, released) in [(binding.native_id.as_deref(), Some(now)), (next, None)] {
            let Some(id) = id else { continue };
            let row = self.natives.entry(id.to_owned()).or_insert_with(|| Native {
                id: id.to_owned(),
                agent_no: binding.agent_no,
                created_at_ms: now,
                released_at_ms: None,
                cleared_at_ms: None,
            });
            if row.agent_no != binding.agent_no
                || id.is_empty()
                || (released.is_none()
                    && (row.cleared_at_ms.is_some() || binding.has_discarded(id)))
                || self.agents.iter().any(|(&agent, a)| {
                    agent != binding.agent_no && a.retired_root.as_deref() == Some(id)
                })
            {
                return false;
            }
            row.released_at_ms = released;
        }
        true
    }

    // A return carries all epoch evidence. A predecessor with only a last
    // cleared worker cannot read this representation safely.
    fn returned(&self, reads_epochs: bool) -> Option<Self> {
        let mut rows = self.workers.iter();
        if (!reads_epochs && rows.next().is_some())
            || self.starts.len() != self.workers.iter().count()
            || self.workers.iter().any(|(id, _)| {
                self.starts
                    .get(id)
                    .is_none_or(|start| !self.agents.contains_key(&start.launch.agent_no))
            })
            || self
                .workers
                .iter()
                .filter(|(_, e)| matches!(e, Epoch::Current | Epoch::Outdated))
                .count()
                > 1
        {
            return None;
        }
        self.publications()?;
        let mut copy = self.clone();
        copy.stored = Image::capture(&self.stored).decode()?;
        copy.refresh();
        Some(copy)
    }

    fn refresh(&mut self) {
        self.workers = self
            .workers
            .iter()
            .map(|(epoch, state)| {
                let disposition = match state {
                    Epoch::Current | Epoch::Outdated => {
                        if self.starts.get(epoch).is_some_and(|start| start.fits(self)) {
                            Epoch::Current
                        } else {
                            Epoch::Outdated
                        }
                    }
                    _ => state,
                };
                (epoch.to_owned(), disposition)
            })
            .collect();
    }

    // Both observations cover the same instant of authority. Epoch IDs
    // are unordered. Never pick the first fitting launch by iteration order.
    fn reconnect(
        &self,
        gate: &Gate,
        observations: &[Connection],
        now: i64,
    ) -> Result<(Self, Seen), Fence> {
        if !gate.admits(self) {
            return Err(Fence::Moved);
        }
        let first = observations.first().ok_or(Fence::Worker(Seen::Unknown))?;
        if first.epoch.is_empty() || observations.iter().any(|it| it != first) {
            return Err(Fence::OtherWorker);
        }
        let mut next = self.clone();
        next.refresh();
        let start = Start {
            launch: first.launch.clone(),
            placement: first.placement.clone(),
            changed_at_ms: now,
        };
        let fit = if start.fits(self) { Fit::Yes } else { Fit::No };
        let seen = next.workers.connected(&first.epoch, fit);
        if seen == Seen::Current && self.workers.get(&first.epoch).is_none() {
            if self.workers.iter().any(|(_, e)| e == Epoch::Cleared) && !first.admitted {
                return Err(Fence::Worker(Seen::Replaceable));
            }
            for (epoch, state) in self.workers.iter() {
                if state != Epoch::Ended {
                    next.starts
                        .get_mut(epoch)
                        .ok_or(Fence::Moved)?
                        .changed_at_ms = now;
                }
            }
            next.starts.insert(first.epoch.clone(), start);
            next.stored.revision = self.stored.revision.checked_add(1).ok_or(Fence::Moved)?;
        }
        Ok((next, seen))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Connection {
    epoch: String,
    placement: Placement,
    launch: Launch,
    admitted: bool,
}
