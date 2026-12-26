//! Keeps the accounts of an owner as they are while a prompt is written for one of them.
//!
//! The main Store has one writer, and a Machine that stops reading would keep it from
//! everybody. So the write holds no transaction but this lock, which only this process
//! knows. That is enough, because everything that turns an account off, revokes it or
//! stores a key for it runs in this process: `mutate_provider_accounts`,
//! `with_portable_account` and `commit_sign_in_with_source`. A new one has to take it too.
use anyhow::{Result, bail};
use parking_lot::Mutex;
use std::{collections::HashMap, sync::Arc, time::Duration};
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
pub(in crate::store) struct Owners(Mutex<HashMap<String, Arc<Owner>>>);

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
    fn of(&self, owner: &str) -> Arc<Owner> {
        Arc::clone(self.0.lock().entry(owner.to_owned()).or_default())
    }

    /// Take it before any transaction, and keep it until the commit.
    pub(super) async fn change(&self, owner: &str) -> Change {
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
