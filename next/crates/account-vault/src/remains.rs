//! Where a credential may still be, read from the files alone. It takes no lock
//! and writes nothing, so it also answers beside a service that runs, or for
//! one that does not start any more.
use crate::{Result, State, Stored, deliveries};
use anyhow::{Context, anyhow, ensure};
use machine_wire::ProviderAccountId;
use std::{collections::BTreeSet, fs, io::ErrorKind, path::Path};

#[derive(Debug, PartialEq, Eq)]
pub enum Remains {
    Nothing,
    SignedIn,
    /// Signed out. These Machines did not confirm yet that their copy is gone.
    Machines(Vec<String>),
}

/// Whether `machine` may still hold a copy, also while the account is signed in.
pub fn held_by(data: &Path, id: &ProviderAccountId, provider: &str, machine: &str) -> Result<bool> {
    let accounts = fs::canonicalize(data)?.join("account-vault/accounts");
    fs::read_dir(&accounts).context("no account vault here")?;
    Ok(deliveries::Deliveries::read(&accounts.join(id.as_str()))?
        .unwiped(provider, true, &BTreeSet::new())
        .iter()
        .any(|m| m == machine))
}

pub fn remains(data: &Path, id: &ProviderAccountId, provider: &str) -> Result<Remains> {
    let accounts = fs::canonicalize(data)?.join("account-vault/accounts");
    fs::read_dir(&accounts).context("no account vault here")?;
    let root = accounts.join(id.as_str());
    let stored = match fs::read(root.join("providers").join(format!("{provider}.json"))) {
        Ok(bytes) => bytes,
        // Nothing was ever entered for it.
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Remains::Nothing),
        Err(error) => return Err(error.into()),
    };
    let stored: Stored =
        serde_json::from_slice(&stored).map_err(|_| anyhow!("damaged vault entry"))?;
    stored.validate()?;
    ensure!(
        stored.account == *id && stored.provider == provider,
        "vault entry belongs elsewhere"
    );
    if stored.state != State::SignedOut {
        return Ok(Remains::SignedIn);
    }
    let waiting = deliveries::Deliveries::read(&root)?.unwiped(provider, true, &BTreeSet::new());
    Ok(if waiting.is_empty() {
        Remains::Nothing
    } else {
        Remains::Machines(waiting)
    })
}
