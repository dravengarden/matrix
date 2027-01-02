//! The exclusive file locks span the lifetime of all clones. Only the
//! in-memory ownership check and a nonblocking poll share a critical section.
use crate::{Journal, id};
use account_authority::{Lift, Owner, State, Store, Taken};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeMap;
use std::panic::Location;
use std::sync::{Arc, Mutex};

type Hook = dyn Fn(&rusqlite::Transaction, &str, &State) -> Result<()> + Send + Sync;
#[derive(Clone, Default)]
pub(crate) struct Owners {
    hook: Option<Arc<Hook>>,
    active: Arc<Mutex<BTreeMap<String, (u64, bool)>>>,
    /// Scopes that share the account of another one, by their own name.
    shared: Arc<Mutex<BTreeMap<String, String>>>,
}

impl Owners {
    pub(crate) fn clear(&self) {
        if let Ok(mut owners) = self.active.lock() {
            owners.clear();
        }
    }

    fn set(&self, account: &str, value: Option<(u64, bool)>) -> Result<()> {
        let mut owners = self
            .active
            .lock()
            .map_err(|_| anyhow::anyhow!("owner unavailable"))?;
        if let Some(value) = value {
            owners.insert(account.to_owned(), value);
        } else {
            owners.remove(account);
        }
        Ok(())
    }
}

fn pending(db: &Connection, account: &str) -> Result<Option<u64>> {
    Ok(db
        .query_row(
            "SELECT max(floor) FROM reviews HAVING max(rowid) >
         coalesce((SELECT reviewed FROM snapshots WHERE scope=?),0)",
            [account],
            |r| r.get(0),
        )
        .optional()?)
}

impl Journal {
    /// `scope` is another place of the account that `account` names. Its
    /// attempts take their numbers from the same sequence. Tell it at every
    /// start, before the first claim.
    pub fn share(&self, scope: &str, account: &str) -> Result<()> {
        id(scope)?;
        id(account)?;
        let mut shared = self
            .1
            .shared
            .lock()
            .map_err(|_| anyhow::anyhow!("owner unavailable"))?;
        ensure!(
            scope != account
                && !shared.contains_key(account)
                && !shared.values().any(|name| name == scope),
            "a shared account has one name"
        );
        shared.insert(scope.to_owned(), account.to_owned());
        Ok(())
    }

    /// The name under which the account of this scope is kept.
    pub fn account(&self, scope: &str) -> String {
        let shared = self.1.shared.lock().unwrap();
        shared.get(scope).map_or(scope, String::as_str).to_owned()
    }

    /// The number that the next claim of this scope gets.
    pub fn next_number(&self, tx: &rusqlite::Transaction, scope: &str) -> Result<u64> {
        let account = self.account(scope);
        let mut scopes: Vec<String> = {
            let shared = self.1.shared.lock().unwrap();
            let same = shared.iter().filter(|(_, name)| **name == account);
            same.map(|(scope, _)| scope.clone()).collect()
        };
        scopes.push(account);
        let mut last: u64 =
            tx.query_row("SELECT coalesce(max(floor),0) FROM reviews", [], |r| {
                r.get(0)
            })?;
        for scope in scopes {
            last = last.max(tx.query_row(
                "SELECT coalesce(max(number),0) FROM attempts WHERE scope=?",
                [scope],
                |r| r.get(0),
            )?);
        }
        ensure!(last < crate::MAX, "sequence exhausted");
        Ok(last + 1)
    }

    /// Attach private rows to each snapshot saved through this handle.
    /// As for write_with, no I/O, reentry or changes to journal-owned rows.
    pub fn with_snapshot(
        mut self,
        hook: impl Fn(&rusqlite::Transaction, &str, &State) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.1.hook = Some(Arc::new(hook));
        self
    }

    /// Pass this to Authority::open for the same account. A failed open
    /// leaves the review pending, even across another process restart.
    pub fn older(&self, account: &str) -> Result<Option<u64>> {
        id(account)?;
        ensure!(!self.needs_review(), "review required");
        self.look(Location::caller(), |db, _| pending(db, account))
    }

    fn acquire(&self, account: &str) -> Result<Taken> {
        id(account)?;
        self.turn(Location::caller(), |db| {
            ensure!(!db.blocked, "review required");
            // Wait out any poll before reading. An unreadable snapshot must
            // never leave the previous owner entitled to write.
            self.1.set(account, None)?;
            let owner = db.next_owner()?;
            let (state, ready) = db.write(|tx| {
                let state: Option<Vec<u8>> = tx
                    .query_row(
                        "SELECT state FROM snapshots WHERE scope=?",
                        [account],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(bytes) = &state {
                    State::read(bytes).map_err(anyhow::Error::msg)?;
                }
                Ok((state, pending(tx, account)?.is_none()))
            })?;
            self.1.set(account, Some((owner, ready)))?;
            Ok(Taken { owner, state })
        })
    }

    fn replace(&self, account: &str, owner: u64, bytes: &[u8]) -> Result<()> {
        id(account)?;
        let state = State::read(bytes).map_err(anyhow::Error::msg)?;
        self.turn(Location::caller(), |db| {
            let current = self
                .1
                .active
                .lock()
                .map_err(|_| anyhow::anyhow!("owner unavailable"))?
                .get(account)
                .copied();
            ensure!(current.is_some_and(|(n, _)| n == owner), "owner changed");
            let access = db.access.clone();
            db.write(|tx| {
                if let Some(floor) = pending(tx, account)? {
                    // A hold from a previous restore may have the very same
                    // floor. Only a new opening can settle this review.
                    let prior: Option<Vec<u8>> = tx
                        .query_row(
                            "SELECT state FROM snapshots WHERE scope=?",
                            [account],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let run = prior
                        .as_deref()
                        .map(State::read)
                        .transpose()
                        .map_err(anyhow::Error::msg)?
                        .map_or(0, |s| s.run);
                    ensure!(
                        run.checked_add(1) == Some(state.run)
                            && state.floor >= floor
                            && state.lost >= floor
                            && state.all_anew
                            && state.leaving.is_none()
                            && state.owner == Owner::Unknown
                            && state.strangers
                            && state.used.spent
                            && state.holds.iter().any(|h| h.lift == Lift::Person
                                && h.since.run == state.run
                                && matches!(h.reason.as_str(), "older_copy" | "too_many_holds")),
                        "older copy must be opened with its reviewed floor"
                    );
                }
                tx.execute(
                    "INSERT INTO snapshots(scope,reviewed,state)
                 VALUES(?,(SELECT coalesce(max(rowid),0) FROM reviews),?)
                 ON CONFLICT(scope) DO UPDATE SET reviewed=excluded.reviewed,state=excluded.state",
                    params![account, bytes],
                )?;
                if let Some(hook) = &self.1.hook {
                    access.extension(|| hook(tx, account, &state))?;
                }
                Ok(())
            })?;
            self.1.set(account, Some((owner, true)))
        })
    }
}

impl Store for Journal {
    fn take(&self, account: &str) -> Result<Taken, String> {
        self.acquire(account).map_err(|e| e.to_string())
    }

    fn save(&self, account: &str, owner: u64, bytes: &[u8]) -> Result<(), String> {
        self.replace(account, owner, bytes)
            .map_err(|e| e.to_string())
    }

    fn while_owned(&self, account: &str, owner: u64, write: &mut dyn FnMut()) -> bool {
        if crate::attached::reentered() || self.2 != std::process::id() || self.0.db.is_poisoned() {
            return false;
        }
        let Ok(owners) = self.1.active.lock() else {
            return false;
        };
        if owners.get(account) != Some(&(owner, true)) {
            return false;
        }
        write();
        true
    }
}

/// The highest number that any account here remembers, and that of its holds.
/// Those never leave the service.
pub(crate) fn highest(db: &Connection) -> Result<(u64, u64)> {
    let (mut last, mut hold) = (0, 0);
    let mut stmt = db.prepare("SELECT state FROM snapshots")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let state = State::read(&row.get::<_, Vec<u8>>(0)?).map_err(anyhow::Error::msg)?;
        hold = hold.max(state.next_hold.saturating_sub(1));
        let import = state.imported.iter().map(|it| it.generation);
        let logins = state.logins.values().map(|login| login.generation);
        let sessions = state.sessions.values().map(|session| session.last);
        last = [last, state.floor, state.lost, state.handover]
            .into_iter()
            .chain(import)
            .chain(logins)
            .chain(sessions)
            .fold(0, u64::max);
    }
    Ok((last, hold))
}

pub(crate) fn restrict(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let mut stmt = tx.prepare("SELECT scope,state FROM snapshots ORDER BY scope")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let scope: String = row.get(0)?;
        let bytes: Vec<u8> = row.get(1)?;
        let mut state = State::read(&bytes).map_err(anyhow::Error::msg)?;
        state.looping = true;
        state.lasted_ms = 0;
        state.strangers = true;
        state.used.spent = true;
        state.admitted = None;
        state.owner = Owner::Unknown;
        state.steps.clear();
        // Both or neither. A gate alone would make the account unreadable.
        state.imported = None;
        state.import_gate = None;
        for slot in state.sessions.values_mut() {
            slot.used.spent = true;
        }
        tx.execute(
            "UPDATE snapshots SET state=? WHERE scope=?",
            params![state.write().map_err(anyhow::Error::msg)?, scope],
        )?;
    }
    Ok(())
}
