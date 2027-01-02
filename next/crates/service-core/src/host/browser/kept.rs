//! Where browser profiles may lie. A Machine keeps the signed-in profile of an
//! account after the account has left the configuration, and does not list it.
//! So the service remembers each place before a browser opens there, until a
//! reset has deleted it. The list lies beside the witness, outside a restored
//! ledger, and holds names only.
use super::{super::Config, Refused};
use anyhow::{Context, Result, ensure};
use aside::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{ErrorKind, Write},
    path::PathBuf,
};
use tempfile::NamedTempFile;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    pub machine_id: String,
    pub account_id: String,
    /// The name of the account when its browser was opened.
    pub scope: String,
}

pub(super) struct Kept {
    path: PathBuf,
    profiles: Mutex<BTreeSet<Profile>>,
}

impl Kept {
    /// A missing list is empty. An unreadable one refuses the start.
    pub fn read(cfg: &Config) -> Result<Self> {
        let mut path = cfg.witness.as_os_str().to_owned();
        path.push(".browsers");
        let path = PathBuf::from(path);
        let profiles = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| anyhow::anyhow!("unreadable list of browser profiles"))?,
            Err(e) if e.kind() == ErrorKind::NotFound => BTreeSet::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            path,
            profiles: Mutex::new(profiles),
        })
    }

    /// Profiles of accounts whose browser is no longer configured there.
    pub fn left(&self, cfg: &BTreeSet<(String, String)>) -> Vec<Profile> {
        let known = self.profiles.lock().unwrap();
        let gone = |p: &&Profile| !cfg.contains(&(p.machine_id.clone(), p.account_id.clone()));
        known.iter().filter(gone).cloned().collect()
    }

    pub fn has(&self, machine: &str, account: &str) -> bool {
        let known = self.profiles.lock().unwrap();
        known
            .iter()
            .any(|p| p.machine_id == machine && p.account_id == account)
    }

    pub fn add(&self, profile: Profile) -> Result<(), Refused> {
        self.change(|all| {
            let new = !all.contains(&profile);
            // A renamed account is still one profile.
            all.retain(|p| {
                (&p.machine_id, &p.account_id) != (&profile.machine_id, &profile.account_id)
            });
            all.insert(profile);
            new
        })
    }

    pub fn remove(&self, machine: &str, account: &str) -> Result<(), Refused> {
        self.change(|all| {
            let before = all.len();
            all.retain(|p| p.machine_id != machine || p.account_id != account);
            all.len() != before
        })
    }

    fn change(&self, edit: impl FnOnce(&mut BTreeSet<Profile>) -> bool) -> Result<(), Refused> {
        let mut known = self.profiles.lock().unwrap();
        let mut next = known.clone();
        if edit(&mut next) {
            self.write(&next).map_err(|_| "browser_list_unavailable")?;
            *known = next;
        }
        Ok(())
    }

    fn write(&self, all: &BTreeSet<Profile>) -> Result<()> {
        let dir = self.path.parent().context("missing directory")?;
        ensure!(dir.is_dir(), "missing directory");
        let mut temp = NamedTempFile::new_in(dir)?;
        temp.write_all(&serde_json::to_vec(all)?)?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path)?;
        File::open(dir)?.sync_all()?;
        Ok(())
    }
}
