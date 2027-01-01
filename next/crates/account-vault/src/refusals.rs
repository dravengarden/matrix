//! How often a credential was refused, for the person who asks whether two
//! Machines ever used up the same one. Only counts: nothing acts on them.
use crate::{Account, files};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

const FILE: &str = "refused.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Refused {
    /// Refreshes that lost against another Machine.
    pub refreshes: u64,
    /// The last generation counted above. A Machine offers a lost refresh
    /// again until it has the current credential.
    pub refreshed: u64,
    /// Sessions whose credential the provider refused.
    pub sessions: u64,
}

type Entries = BTreeMap<String, BTreeMap<String, Refused>>;

#[derive(Default)]
pub(crate) struct Refusals(Entries);

impl Refusals {
    pub fn load(root: &Path) -> Self {
        Self(
            fs::read(root.join(FILE))
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default(),
        )
    }
}

impl Account {
    /// `machine` offered another credential for `generation` than the one
    /// that won. `false`: this one was counted before.
    pub fn refresh_refused(&self, provider: &str, machine: &str, generation: u64) -> Result<bool> {
        let mut refusals = self.refusals.lock().unwrap();
        let entry = entry(&mut refusals, provider, machine);
        if entry.refreshed >= generation {
            return Ok(false);
        }
        entry.refreshes += 1;
        entry.refreshed = generation;
        files::write(&self.root.join(FILE), &serde_json::to_vec(&refusals.0)?)?;
        Ok(true)
    }

    pub fn session_refused(&self, provider: &str, machine: &str) -> Result<()> {
        let mut refusals = self.refusals.lock().unwrap();
        entry(&mut refusals, provider, machine).sessions += 1;
        files::write(&self.root.join(FILE), &serde_json::to_vec(&refusals.0)?)
    }

    pub fn refused(&self, provider: &str, machine: &str) -> Refused {
        entry(&mut self.refusals.lock().unwrap(), provider, machine).clone()
    }
}

fn entry<'a>(refusals: &'a mut Refusals, provider: &str, machine: &str) -> &'a mut Refused {
    let machines = refusals.0.entry(provider.into()).or_default();
    machines.entry(machine.into()).or_default()
}
