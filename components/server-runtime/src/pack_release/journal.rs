//! A rename commits artifact, signature, rollback target and high water together.
//! No pruning or selection by directory scan. Orphan staging files are inert.
#[cfg(test)]
use super::{Policy, Prepare};
use super::{Record, Release, hex_sha256};
use anyhow::{Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Verified,
    Prepared,
    Created,
    Written,
    Synced,
    Renamed,
    Durable,
    Published,
}

const MAX_BYTES: u64 = 5 * 1024 * 1024;

pub(super) struct Journal {
    dir: PathBuf,
    lock: File,
    uncertain: bool,
}

impl Journal {
    pub(super) fn create(path: &Path, baseline: &Release, first: &Record) -> Result<Self> {
        // Explicit bootstrap only. A missing or damaged record on restart
        // must never reset the highest accepted number.
        fs::create_dir(path)?;
        // The operator may run with a restrictive umask. The separate
        // Controller user must be able to traverse this public journal.
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        File::open(path.parent().unwrap())?.sync_all()?;
        let mut journal = Self::open(path)?;
        journal.write("baseline", baseline, |_| {})?;
        journal.commit(first, |_| {})?;
        Ok(journal)
    }

    pub(super) fn open(path: &Path) -> Result<Self> {
        let lock = File::open(path)?;
        lock.try_lock()?;
        Ok(Self {
            dir: path.to_owned(),
            lock,
            uncertain: false,
        })
    }

    fn read<T: DeserializeOwned>(dir: &Path, name: &str) -> Result<T> {
        let mut bytes = Vec::new();
        File::open(dir.join(name))?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_BYTES && bytes.len() > 64,
            "invalid release record"
        );
        let (digest, data) = bytes.split_at(64);
        ensure!(
            digest == hex_sha256(data).as_bytes(),
            "damaged release record"
        );
        Ok(serde_json::from_slice(data)?)
    }

    // Each selection is an atomic file. The baseline never changes.
    pub(super) fn snapshot(dir: &Path) -> Result<(Record, Release)> {
        Ok((Self::read(dir, "selection")?, Self::read(dir, "baseline")?))
    }

    pub(super) fn baseline(&self) -> Result<Release> {
        Self::read(&self.dir, "baseline")
    }
    pub(super) fn record(&self) -> Result<Record> {
        Self::read(&self.dir, "selection")
    }

    // A previous host can read its separate pin without interpreting a
    // newer selection or lowering the forward high water. Never writable.
    #[cfg(test)]
    pub(super) fn previous_host<P: Prepare>(
        &self,
        policy: &Policy,
        prepare: &P,
    ) -> Result<P::View> {
        let baseline = policy.verify(&self.baseline()?)?;
        policy.admit(&baseline)?;
        prepare.prepare(&baseline.pack)
    }

    pub(super) fn commit(&mut self, record: &Record, step: impl Fn(Step)) -> Result<()> {
        self.write("selection", record, step)
    }

    fn write(&mut self, name: &str, value: &impl Serialize, step: impl Fn(Step)) -> Result<()> {
        ensure!(!self.uncertain, "reopen after uncertain publication");
        let bytes = serde_json::to_vec(value)?;
        ensure!(
            bytes.len() as u64 + 64 <= MAX_BYTES,
            "release record too large"
        );
        let mut tmp = NamedTempFile::new_in(&self.dir)?;
        step(Step::Created);
        tmp.write_all(hex_sha256(&bytes).as_bytes())?;
        tmp.write_all(&bytes)?;
        step(Step::Written);
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))?;
        tmp.as_file().sync_all()?;
        step(Step::Synced);
        self.uncertain = true;
        tmp.persist(self.dir.join(name))?;
        step(Step::Renamed);
        self.lock.sync_all()?;
        self.uncertain = false;
        step(Step::Durable);
        Ok(())
    }
}
