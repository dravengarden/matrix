//! Which generation every Machine has applied. The resend pass delivers again
//! wherever an acknowledgement is missing. Losing this file costs a resend, and
//! the wipe of a Machine that has no place in the settings any more.
//!
//! Generation 0: the Machine may hold a copy and confirmed none. A Machine whose
//! last number is that of a wipe holds nothing.
use crate::{Account, State, files};
use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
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
    /// The last wipe that left for this Machine. Whatever it held before is
    /// gone, or may be.
    #[serde(default)]
    pub wipe: u64,
    /// The contract and the projection of what this Machine may hold, once a
    /// sign-in for another contract replaced it here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<(String, String)>,
}
impl Delivery {
    fn wiped(&self) -> bool {
        self.generation == self.wipe && self.wipe > 0
    }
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
        Self::read(root).unwrap_or_default()
    }

    /// Without a file nothing ever left for a Machine.
    pub fn read(root: &Path) -> Result<Self> {
        let stored: Entries<Delivery> = match fs::read(root.join(FILE)) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| anyhow!("damaged delivery record"))?
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Entries::default(),
            Err(error) => return Err(error.into()),
        };
        let observe = |machines: BTreeMap<String, Delivery>| {
            machines
                .into_iter()
                .map(|(machine, delivery)| (machine, Observed::new(delivery)))
                .collect()
        };
        Ok(Self(
            stored
                .into_iter()
                .map(|(provider, machines)| (provider, observe(machines)))
                .collect(),
        ))
    }

    pub fn unwiped(&self, provider: &str, out: bool, places: &BTreeSet<String>) -> Vec<String> {
        let machines = self.0.get(provider).into_iter().flatten();
        machines
            .filter(|(machine, known)| {
                !known.delivery.wiped() && (out || !places.contains(*machine))
            })
            .map(|(machine, _)| machine.clone())
            .collect()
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
        let known = self.delivery(provider, machine).map(|known| known.delivery);
        let wipe = known.as_ref().map_or(0, |known| known.wipe);
        // It has a place again and refuses every number up to its wipe.
        if self
            .status(provider)
            .is_some_and(|s| s.state != State::SignedOut && s.generation <= wipe)
        {
            self.renew(provider)?;
        }
        if known.is_some_and(|known| known.enrolment == enrolment && !known.wiped()) {
            return Ok(());
        }
        self.note(provider, machine, |known| {
            known.generation = 0;
            known.enrolment = enrolment.into();
            true
        })
    }

    /// Every Machine that may still hold a copy it is not to have: one without
    /// a place in `places`, and after a sign-out each of them.
    pub fn unwiped(&self, provider: &str, places: &BTreeSet<String>) -> Vec<String> {
        let Some(status) = self.status(provider) else {
            return Vec::new();
        };
        let out = status.state == State::SignedOut;
        self.deliveries
            .lock()
            .unwrap()
            .unwiped(provider, out, places)
    }

    /// The last wipe that left for `machine`, or 0.
    pub fn wipe_of(&self, provider: &str, machine: &str) -> u64 {
        self.delivery(provider, machine)
            .map_or(0, |known| known.delivery.wipe)
    }

    /// A wipe left for `machine`, and it confirmed nothing after it.
    pub fn owes_since_wipe(&self, provider: &str, machine: &str) -> bool {
        self.delivery(provider, machine)
            .is_some_and(|known| known.delivery.generation < known.delivery.wipe)
    }

    pub(crate) fn wiping(&self, provider: &str, machine: &str, number: u64) -> Result<()> {
        self.note(provider, machine, |known| {
            known.wipe = number;
            true
        })
    }

    /// `machine` holds nothing any more.
    pub fn wiped(
        &self,
        provider: &str,
        (machine, enrolment): (&str, &str),
        number: u64,
    ) -> Result<()> {
        self.note(provider, machine, |known| {
            let newer = known.generation <= number;
            if newer {
                *known = Delivery {
                    generation: number,
                    enrolment: enrolment.into(),
                    wipe: number,
                    contract: None,
                };
            }
            newer
        })
    }

    /// Before a sign-in for another contract replaces this one: each Machine
    /// that may hold a copy refuses a wipe that names any other contract.
    pub(crate) fn outdated(&self, provider: &str, contract: &(String, String)) -> Result<()> {
        let mut deliveries = self.deliveries.lock().unwrap();
        for known in deliveries
            .0
            .entry(provider.into())
            .or_default()
            .values_mut()
        {
            if !known.delivery.wiped() && known.delivery.contract.is_none() {
                known.delivery.contract = Some(contract.clone());
            }
        }
        deliveries.save(&self.root)
    }

    fn note(
        &self,
        provider: &str,
        machine: &str,
        change: impl FnOnce(&mut Delivery) -> bool,
    ) -> Result<()> {
        let mut deliveries = self.deliveries.lock().unwrap();
        let machines = deliveries.0.entry(provider.into()).or_default();
        let mut known = machines.get(machine).map_or_else(
            || Delivery {
                generation: 0,
                enrolment: String::new(),
                wipe: 0,
                contract: None,
            },
            |known| known.delivery.clone(),
        );
        if !change(&mut known) {
            return Ok(());
        }
        machines.insert(machine.into(), Observed::new(known));
        // A failed write only means one more delivery after a restart.
        deliveries.save(&self.root)
    }

    /// `machine` applied `generation`. An older receipt changes nothing.
    pub fn delivered(
        &self,
        provider: &str,
        (machine, enrolment): (&str, &str),
        generation: u64,
    ) -> Result<()> {
        let newest = self.status(provider).is_some_and(|s| s.since <= generation);
        self.note(provider, machine, |known| {
            let newer = known.enrolment != enrolment || known.generation <= generation;
            if newer {
                known.generation = generation;
                known.enrolment = enrolment.into();
                if newest {
                    known.contract = None;
                }
            }
            newer
        })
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
                ..observed.delivery.clone()
            }),
        );
        deliveries.save(&self.root)?;
        Ok(true)
    }

    /// The Machines that have not applied the current generation, wipes included.
    pub fn missing(&self, provider: &str, recipients: &[Recipient]) -> Vec<String> {
        let Some((state, made)) = self
            .providers
            .read()
            .unwrap()
            .get(provider)
            .map(|stored| (stored.state, stored.made))
        else {
            return Vec::new();
        };
        recipients
            .iter()
            .filter(|(machine, enrolment)| {
                self.delivery(provider, machine).is_none_or(|known| {
                    known.delivery.enrolment != *enrolment
                        || known.delivery.generation < made
                        || state != State::SignedOut && known.delivery.wiped()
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
