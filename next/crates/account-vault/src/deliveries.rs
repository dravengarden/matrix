//! Which generation every Machine has applied. The resend pass delivers again
//! wherever an acknowledgement is missing. Losing this file costs a resend, and
//! the wipe of a Machine that has no place in the settings any more.
//!
//! Generation 0: the Machine may hold a copy and confirmed none.
use crate::{Account, State, files};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

const FILE: &str = "deliveries.json";

/// A Machine and its enrolment. A Machine enrolled anew starts without any
/// acknowledgement.
pub type Recipient = (String, String);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delivery {
    pub generation: u64,
    pub enrolment: String,
}

/// The revision is never reused in this process, so a late observation cannot
/// remove an acknowledgement that came after it, even an equal one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observed {
    pub delivery: Delivery,
    revision: u64,
}

impl Observed {
    fn new(delivery: Delivery) -> Self {
        static REVISION: AtomicU64 = AtomicU64::new(1);
        Self {
            delivery,
            revision: REVISION.fetch_add(1, Ordering::Relaxed),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Distribution {
    Pending,
    Partial,
    Failed,
    Current,
}

type Entries<T> = BTreeMap<String, BTreeMap<String, T>>;

#[derive(Default)]
pub(crate) struct Deliveries(Entries<Observed>);

impl Deliveries {
    pub fn load(root: &Path) -> Self {
        let stored: Entries<Delivery> = fs::read(root.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let observe = |machines: BTreeMap<String, Delivery>| {
            machines
                .into_iter()
                .map(|(machine, delivery)| (machine, Observed::new(delivery)))
                .collect()
        };
        Self(
            stored
                .into_iter()
                .map(|(provider, machines)| (provider, observe(machines)))
                .collect(),
        )
    }

    fn save(&self, root: &Path) -> Result<()> {
        let stored: Entries<&Delivery> = self
            .0
            .iter()
            .map(|(provider, machines)| {
                let machines = machines
                    .iter()
                    .map(|(machine, observed)| (machine.clone(), &observed.delivery))
                    .collect();
                (provider.clone(), machines)
            })
            .collect();
        files::write(&root.join(FILE), &serde_json::to_vec(&stored)?)
    }
}

impl Account {
    /// Before anything leaves for `machine`: from here on it may hold a copy.
    pub fn offered(&self, provider: &str, (machine, enrolment): (&str, &str)) -> Result<()> {
        let known = self.delivery(provider, machine);
        if known.is_some_and(|known| known.delivery.enrolment == enrolment) {
            return Ok(());
        }
        self.delivered(provider, (machine, enrolment), 0)
    }

    /// After a sign-out: every Machine that may still hold a copy.
    pub fn unwiped(&self, provider: &str) -> Vec<String> {
        let Some(wipe) = self
            .status(provider)
            .filter(|status| status.state == State::SignedOut)
        else {
            return Vec::new();
        };
        let deliveries = self.deliveries.lock().unwrap();
        let machines = deliveries.0.get(provider).into_iter().flatten();
        machines
            .filter(|(_, known)| known.delivery.generation < wipe.generation)
            .map(|(machine, _)| machine.clone())
            .collect()
    }

    /// `machine` applied `generation`. An older receipt changes nothing.
    pub fn delivered(
        &self,
        provider: &str,
        (machine, enrolment): (&str, &str),
        generation: u64,
    ) -> Result<()> {
        let mut deliveries = self.deliveries.lock().unwrap();
        let machines = deliveries.0.entry(provider.into()).or_default();
        if machines.get(machine).is_some_and(|known| {
            known.delivery.enrolment == enrolment && known.delivery.generation > generation
        }) {
            return Ok(());
        }
        machines.insert(
            machine.into(),
            Observed::new(Delivery {
                generation,
                enrolment: enrolment.into(),
            }),
        );
        // A failed write only means one more delivery after a restart.
        deliveries.save(&self.root)
    }

    pub fn delivery(&self, provider: &str, machine: &str) -> Option<Observed> {
        let deliveries = self.deliveries.lock().unwrap();
        deliveries.0.get(provider)?.get(machine).cloned()
    }

    /// The Machine shows that it does not hold what `observed` says: deliver
    /// again, unless a newer acknowledgement has come since.
    pub fn undelivered(&self, provider: &str, machine: &str, observed: &Observed) -> Result<bool> {
        let mut deliveries = self.deliveries.lock().unwrap();
        let Some(machines) = deliveries.0.get_mut(provider) else {
            return Ok(false);
        };
        if machines.get(machine) != Some(observed) {
            return Ok(false);
        }
        machines.insert(
            machine.into(),
            Observed::new(Delivery {
                generation: 0,
                enrolment: observed.delivery.enrolment.clone(),
            }),
        );
        deliveries.save(&self.root)?;
        Ok(true)
    }

    /// The Machines that have not applied the current generation, wipes included.
    pub fn missing(&self, provider: &str, recipients: &[Recipient]) -> Vec<String> {
        let Some(current) = self.status(provider) else {
            return Vec::new();
        };
        recipients
            .iter()
            .filter(|(machine, enrolment)| {
                self.delivery(provider, machine).is_none_or(|known| {
                    known.delivery.enrolment != *enrolment
                        || known.delivery.generation < current.generation
                })
            })
            .map(|(machine, _)| machine.clone())
            .collect()
    }

    /// `failed` are the Machines whose latest delivery failed. Computed, not
    /// stored: it can never contradict the acknowledgements.
    pub fn distribution(
        &self,
        provider: &str,
        recipients: &[Recipient],
        failed: &BTreeSet<String>,
    ) -> Distribution {
        let missing = self.missing(provider, recipients);
        if missing.is_empty() {
            Distribution::Current
        } else if missing.len() < recipients.len() {
            Distribution::Partial
        } else if missing.iter().any(|machine| failed.contains(machine)) {
            Distribution::Failed
        } else {
            Distribution::Pending
        }
    }
}
