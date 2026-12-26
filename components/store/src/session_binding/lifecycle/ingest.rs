//! Partition a checked batch by session. A proposal has no acknowledgement
//! method without the result of its joined commit.
use super::*;
use crate::transcript::position::Position;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Event {
    pub position: Position,
    pub transcript: Value,
    pub observed: Value,
    pub usage: Value,
    pub inbox: Vec<Value>,
    pub completion: Option<Completion>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Completion {
    pub context: u64,
    pub message: String,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(super) struct Journal {
    pub events: BTreeMap<(String, u64), Event>,
    pub through: BTreeMap<String, u64>,
    pub completions: BTreeMap<(u64, String), Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Input {
    pub gate: Gate,
    pub read: i64,
    pub report: Option<Report>,
    pub events: Vec<Event>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refusal {
    Missing,
    Changed,
    Gap,
    Conflict,
    Fenced(Fence),
}

impl From<Fence> for Refusal {
    fn from(fence: Fence) -> Self {
        Self::Fenced(fence)
    }
}

#[derive(Debug)]
pub(super) struct Proposal {
    before: Snapshot,
    gate: Gate,
    after: Snapshot,
    positions: Vec<Position>,
}

impl Proposal {
    // Called with a fresh checked snapshot, under the caller's exclusion.
    pub(super) fn recheck(&self, current: &Snapshot, gate: &Gate) -> Option<&Snapshot> {
        (current == &self.before && gate == &self.gate && gate.admits(current))
            .then_some(&self.after)
    }

    // The integrator supplies a positive commit observation for this ID
    // only after all participating rows and the durable position commit.
    pub(super) fn acknowledgements(&self, committed: Option<&Snapshot>) -> &[Position] {
        if committed == Some(&self.after) {
            &self.positions
        } else {
            &[]
        }
    }
}

impl Journal {
    fn append(&mut self, event: &Event) -> Result<bool, Refusal> {
        let Position {
            worker_epoch,
            durable,
        } = &event.position;
        let key = (worker_epoch.clone(), *durable);
        let through = self.through.entry(worker_epoch.clone()).or_default();
        if *durable <= *through {
            return if self.events.get(&key) == Some(event) {
                Ok(false)
            } else {
                Err(Refusal::Conflict)
            };
        }
        if through.checked_add(1) != Some(*durable) {
            return Err(Refusal::Gap);
        }
        if let Some(done) = &event.completion {
            let completion = (done.context, done.message.clone());
            if done.message.is_empty() || self.completions.contains_key(&completion) {
                return Err(Refusal::Conflict);
            }
            self.completions.insert(completion, done.value.clone());
        }
        self.events.insert(key, event.clone());
        *through = *durable;
        Ok(true)
    }
}

fn prepare(state: &Snapshot, input: &Input, now: i64) -> Result<Proposal, Refusal> {
    let report = input.report.as_ref().ok_or(Refusal::Missing)?;
    if input.events.is_empty() || report.epoch.is_empty() {
        return Err(Refusal::Missing);
    }
    if input
        .events
        .iter()
        .any(|e| e.position.worker_epoch != report.epoch)
    {
        return Err(Fence::OtherWorker.into());
    }
    if !input.gate.admits(state) || input.read != state.stored.revision {
        return Err(Refusal::Changed);
    }
    // Report.writer is transport metadata, never proof of storage authority.
    let (mut next, seen) = if let Some(launch) = &report.launch {
        let connection = Connection {
            epoch: report.epoch.clone(),
            placement: input.gate.placement.clone(),
            launch: launch.clone(),
            admitted: false,
        };
        state.reconnect(&input.gate, &[connection], now)?
    } else {
        let mut next = state.clone();
        next.refresh();
        let seen = next.workers.connected(&report.epoch, Fit::Untold);
        (next, seen)
    };
    if !seen.output_counts() || next.workers.current() != Some(&report.epoch) {
        return Err(Fence::Worker(seen).into());
    }
    let mut positions = Vec::new();
    let mut advanced = false;
    for event in &input.events {
        advanced |= next.ingest.append(event)?;
        positions.push(event.position.clone());
    }
    if let Some(id) = report.native.as_deref() {
        if next.stored.binding.has_discarded(id) {
            return Err(Fence::Discarded.into());
        }
        if next.stored.revision == i64::MAX {
            return Err(Refusal::Changed);
        }
        if let Some(changed) = next.stored.reported(id) {
            if !advanced {
                return Err(Refusal::Conflict);
            }
            if !next.track(Some(id), now) {
                return Err(Fence::Discarded.into());
            }
            next.stored = changed;
        }
    }
    next.publications().ok_or(Refusal::Changed)?;
    Ok(Proposal {
        before: state.clone(),
        after: next,
        gate: input.gate.clone(),
        positions,
    })
}

pub(super) fn partition(
    checked: &BTreeMap<String, Snapshot>,
    inputs: BTreeMap<String, Input>,
    now: i64,
) -> BTreeMap<String, Result<Proposal, Refusal>> {
    inputs
        .into_iter()
        .map(|(session, input)| {
            let result = checked
                .get(&session)
                .filter(|state| state.identity.session == session)
                .ok_or(Refusal::Missing)
                .and_then(|state| prepare(state, &input, now));
            (session, result)
        })
        .collect()
}
