//! Keeps the accounts of an owner as they are while a prompt is written for one of them.
//!
//! The main Store has one writer, and a Machine that stops reading would keep it from
//! everybody. So the write holds no transaction but this lock, which only this process
//! knows.
//!
//! Everything that writes the value of `provider_account_registries`, or stores a key,
//! takes it before its transaction and keeps it until the commit. A test reads the source
//! for those that do not. The exception is `retire_legacy_card_rows`, which runs before
//! anything is served.
//!
//! All Stores of one database in this process share it, see [`Owners::of_database`]. The
//! Controller has one for each database, under its lock file.
//!
//! The commands `machine-enroll` and `machine-revoke` open a Store beside it in a process
//! of their own, where this lock does not reach. Nothing that they do, not even a
//! migration, changes a registry, a sign-in or a key. A test holds that for migrations.
use crate::store::account_controls::changes::Changes;
use anyhow::{Context as _, Result, bail};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Weak},
    time::Duration,
};
use tokio::sync::{OwnedRwLockWriteGuard, RwLock, watch};

/// How long a write goes on once a change waits for it, and how long it waits for one.
pub(super) const YIELD: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Owner {
    accounts: Arc<RwLock<()>>,
    /// How many changes wait or are being made.
    changes: watch::Sender<usize>,
}

#[derive(Default)]
pub(in crate::store) struct Owners {
    owners: Mutex<HashMap<String, Arc<Owner>>>,
    /// Kept here because it is shared in the same way.
    pub(in crate::store) admission: Arc<Changes>,
}

static DATABASES: LazyLock<Mutex<HashMap<PathBuf, Weak<Owners>>>> = LazyLock::new(Mutex::default);

/// While it lives nothing is written for the owner.
pub(in crate::store) struct Change {
    _alone: OwnedRwLockWriteGuard<()>,
    _wanted: Wanted,
}

struct Wanted(Arc<Owner>);

impl Drop for Wanted {
    fn drop(&mut self) {
        self.0.changes.send_modify(|changes| *changes -= 1);
    }
}

impl Owners {
    /// The same for every Store of the file at `database`. One in memory has its own.
    pub(in crate::store) fn of_database(database: Option<&Path>) -> Result<Arc<Self>> {
        let Some(database) = database else {
            return Ok(Arc::default());
        };
        let database = (database.canonicalize()).context("finding the file of the Store")?;
        let mut all = DATABASES.lock();
        all.retain(|_, owners| owners.strong_count() > 0);
        let known = all.get(&database).and_then(Weak::upgrade);
        Ok(known.unwrap_or_else(|| {
            let owners = Arc::<Self>::default();
            all.insert(database, Arc::downgrade(&owners));
            owners
        }))
    }

    fn of(&self, owner: &str) -> Arc<Owner> {
        Arc::clone(self.owners.lock().entry(owner.to_owned()).or_default())
    }

    /// Take it before any transaction, and keep it until the commit.
    pub(in crate::store) async fn change(&self, owner: &str) -> Change {
        let of = self.of(owner);
        of.changes.send_modify(|changes| *changes += 1);
        let accounts = Arc::clone(&of.accounts);
        let wanted = Wanted(of);
        Change {
            _alone: accounts.write_owned().await,
            _wanted: wanted,
        }
    }

    /// Do `work` while no account of the owner changes. A change that waits for longer
    /// than [`YIELD`] ends it where it is.
    pub(super) async fn unchanged<T>(
        &self,
        owner: &str,
        work: impl Future<Output = Result<T>> + Send,
    ) -> Result<T> {
        let of = self.of(owner);
        let accounts = Arc::clone(&of.accounts).read_owned();
        let Ok(_unchanged) = tokio::time::timeout(YIELD, accounts).await else {
            bail!("account_changes")
        };
        let mut changes = of.changes.subscribe();
        tokio::select! {
            biased;
            done = work => done,
            () = overdue(&mut changes) => bail!("account_change_waits"),
        }
    }
}

async fn overdue(changes: &mut watch::Receiver<usize>) {
    loop {
        if changes.wait_for(|waiting| *waiting > 0).await.is_err() {
            return;
        }
        let gone = changes.wait_for(|waiting| *waiting == 0);
        if tokio::time::timeout(YIELD, gone).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests;
