//! Keeps the accounts of an owner as they are while a prompt is written for one of them.
//!
//! The main Store has one writer, and a Machine that stops reading would keep it from
//! everybody. So the write holds no transaction but this lock, which only this process
//! knows.
//!
//! Everything that writes the value of `provider_account_registries`, or stores a key,
//! takes it before its transaction and hands it to the commit, which keeps it to its end,
//! see [`crate::store::finish`]. A test reads the source for those that do not. The exception is `retire_legacy_card_rows`, which runs before
//! anything is served.
//!
//! All Stores of one database in this process share it, see [`Owners::of_database`]. The
//! Controller has one for each database, under its lock file. The lock assumes that a
//! database has one path: hard links and shared databases in memory are not seen as one.
//!
//! The commands `machine-enroll` and `machine-revoke` open a Store beside it in a process
//! of their own, where this lock does not reach. Nothing that they do, not even a
//! migration, changes a registry, a sign-in or a key. A test holds that for migrations.
use crate::store::account_controls::changes::Changes;
use anyhow::{Context as _, Result, bail};
use parking_lot::Mutex;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Weak},
    time::Duration,
};
use tokio::sync::{OwnedRwLockWriteGuard, RwLock, watch};
use tokio::time::Instant;

/// How long a write goes on once a change waits for it, and how long it waits for one.
pub(super) const YIELD: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Owner {
    accounts: Arc<RwLock<()>>,
    changes: watch::Sender<Changing>,
}

/// The changes that wait or are being made, each with the time from which on it is
/// overdue. That is fixed as it begins to wait.
#[derive(Default)]
struct Changing {
    next: u64,
    overdue: BTreeMap<u64, Instant>,
}

impl Changing {
    /// The first of them.
    fn overdue(&self) -> Option<Instant> {
        self.overdue.first_key_value().map(|(_, at)| *at)
    }
}

/// Of a write that goes on while no account of its owner changes.
#[derive(Clone)]
pub struct Unchanged(Arc<Owner>);

impl Unchanged {
    /// Whether a change waits for longer than the write may go on. Nothing more may begin
    /// then, even if whoever would stop it has not run yet.
    #[must_use]
    pub fn change_is_overdue(&self) -> bool {
        let overdue = self.0.changes.borrow().overdue();
        overdue.is_some_and(|at| at <= Instant::now())
    }
}

#[derive(Default)]
pub(in crate::store) struct Owners {
    owners: Mutex<HashMap<String, Arc<Owner>>>,
    /// Kept here because it is shared in the same way.
    pub(in crate::store) admission: Arc<Changes>,
}

static DATABASES: LazyLock<Mutex<HashMap<PathBuf, Weak<Owners>>>> = LazyLock::new(Mutex::default);

/// While it or a copy of it lives nothing is written for the owner.
#[derive(Clone)]
pub(in crate::store) struct Change(#[expect(dead_code, reason = "a guard")] Arc<Alone>);

struct Alone {
    _alone: OwnedRwLockWriteGuard<()>,
    _wanted: Wanted,
}

struct Wanted(Arc<Owner>, u64);

impl Drop for Wanted {
    fn drop(&mut self) {
        self.0.changes.send_modify(|changes| {
            changes.overdue.remove(&self.1);
        });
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

    /// Take it before any transaction, and give it to the commit.
    pub(in crate::store) async fn change(&self, owner: &str) -> Change {
        let of = self.of(owner);
        let mut mine = 0;
        of.changes.send_modify(|changes| {
            mine = changes.next;
            changes.next += 1;
            changes.overdue.insert(mine, Instant::now() + YIELD);
        });
        let accounts = Arc::clone(&of.accounts);
        let wanted = Wanted(of, mine);
        Change(Arc::new(Alone {
            _alone: accounts.write_owned().await,
            _wanted: wanted,
        }))
    }

    /// Do `work` while no account of the owner changes. A change that waits for longer
    /// than [`YIELD`] ends it where it is, also if it could go on just then.
    pub(super) async fn unchanged<T, F: Future<Output = Result<T>> + Send>(
        &self,
        owner: &str,
        work: impl FnOnce(Unchanged) -> F + Send,
    ) -> Result<T> {
        let of = self.of(owner);
        let accounts = Arc::clone(&of.accounts).read_owned();
        let Ok(_unchanged) = tokio::time::timeout(YIELD, accounts).await else {
            bail!("account_changes")
        };
        let mut changes = of.changes.subscribe();
        let work = work(Unchanged(of));
        tokio::select! {
            biased;
            () = overdue(&mut changes) => bail!("account_change_waits"),
            done = work => done,
        }
    }
}

async fn overdue(changes: &mut watch::Receiver<Changing>) {
    loop {
        let overdue = changes.borrow_and_update().overdue();
        let Some(at) = overdue else {
            if changes.changed().await.is_err() {
                return;
            }
            continue;
        };
        tokio::select! {
            biased;
            () = tokio::time::sleep_until(at) => return,
            more = changes.changed() => if more.is_err() {
                return;
            },
        }
    }
}

#[cfg(test)]
mod tests;
