//! Every moved domain that has rows of sessions, and what a purge does with them.
//!
//! The rows of a session that its actor has go in the commit that decides the purge, with
//! [`forget`]. Those of any other session go once the main Store has noted its purge: that
//! commit comes first, and [`Store::forget_purged_session_rows`] does the rest, also after
//! a crash. Transcripts and work are not here. They have passes of their own.
use std::collections::BTreeSet;

use anyhow::Result;
use tokio::{sync::RwLockReadGuard, task::spawn_blocking};

use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger, WriteClass},
    file_origin::has_table,
    session_rows::{self, SessionTables},
    store::{
        Store,
        ledger_place::{Domain, Source, has},
    },
};

/// A domain with rows of sessions. It has to be in [`DOMAINS`].
pub(in crate::store) trait SessionRows: Domain {
    /// Every session that has rows here, each once.
    fn sessions(db: &Connection) -> Result<Vec<String>>;
    /// The Hub has already committed this purge. A pending cleanup may defer
    /// this session without aborting other sessions or the following domains.
    fn defer_after_purge(_db: &Connection, _session: &str) -> Result<bool> {
        Ok(false)
    }
    /// Remove what only this session has. A row that another one shares stays, or loses
    /// the reference. Repeating it changes nothing. What is still open has to refuse the
    /// purge before, and never ends here.
    fn forget(tx: &CoreTx<'_, Self>, session: &str) -> Result<()>;
}

/// Its ledger, and the domain does not move as long as the first is held.
type Open<'a> = (RwLockReadGuard<'a, Source>, Ledger);

struct Entry {
    name: &'static str,
    open: fn(&Store) -> Option<Open<'_>>,
    sessions: fn(&Connection) -> Result<Vec<String>>,
    defer_after_purge: fn(&Connection, &str) -> Result<bool>,
    forget: fn(&CoreTx<'_, SessionTables>, &str) -> Result<()>,
}

/// Add a domain with `entry::<ItsTables>()`.
static DOMAINS: &[Entry] = &[
    entry::<crate::store::swarm_workers::Workers>(),
    #[cfg(test)]
    entry::<crate::store::ledger_place::model_tests::ModelTables>(),
];

const fn entry<D: SessionRows>() -> Entry {
    Entry {
        name: D::NAME,
        // Not while it moves or nobody is certain where it is. The next pass sees it.
        open: |store| {
            let place = D::place(store);
            let source = place.source()?;
            if !matches!(*source, Source::Home(_)) {
                return None;
            }
            Some((source, place.opened()?))
        },
        sessions: |db| {
            if has::<D>(db)? {
                D::sessions(db)
            } else {
                Ok(Vec::new())
            }
        },
        defer_after_purge: D::defer_after_purge,
        forget: |tx, session| {
            if has::<D>(tx)? {
                D::forget(&tx.of::<D>(), session)?;
            }
            Ok(())
        },
    }
}

/// Remove the rows of the session from every domain that this ledger has. For the commit
/// that decides its purge.
///
/// # Errors
/// When a row cannot be removed. The whole commit has to fail then.
pub fn forget<T: CoreTables>(tx: &CoreTx<'_, T>, session: &str) -> Result<()> {
    for domain in DOMAINS {
        (domain.forget)(&tx.of::<SessionTables>(), session)?;
    }
    Ok(())
}

/// An actor in this ledger has the session. Its purge is decided here and nowhere else, so
/// a note of the main Store can only be from another line of it.
fn lives_here(db: &Connection, session: &str) -> Result<bool> {
    Ok(has_table(db, "core_session_owners")? && session_rows::generation(db, session)?.is_some())
}

impl Store {
    /// Remove from the ledger what it has of sessions that the main Store has purged. Call
    /// it after each purge. Repeating it does no harm. Returns how many sessions had rows.
    ///
    /// # Errors
    /// When either database cannot be read or written. The next call goes on.
    pub async fn forget_purged_session_rows(&self) -> Result<usize> {
        if self.every_session_held().is_some() {
            // This main Store is perhaps not the one that belongs to the ledger.
            return Ok(0);
        }
        let mut forgotten = 0;
        for domain in DOMAINS {
            let Some((_stay, ledger)) = (domain.open)(self) else {
                continue;
            };
            let look = ledger.clone();
            let sessions = spawn_blocking(move || look.read(domain.sessions)).await??;
            let missing = self.missing_sessions(sessions).await?;
            if !missing.unknown.is_empty() {
                tracing::warn!(
                    domain = domain.name,
                    sessions = missing.unknown.len(),
                    "the ledger has rows of sessions that are missing without a purge; they stay"
                );
            }
            if missing.purged.is_empty() {
                continue;
            }
            let purged: BTreeSet<String> = missing.purged.into_iter().collect();
            forgotten += ledger
                .core::<SessionTables, _>(WriteClass::Control, move |tx| {
                    let mut gone = 0;
                    for session in &purged {
                        if !lives_here(tx, session)? {
                            if (domain.defer_after_purge)(tx, session)? {
                                tracing::warn!(
                                    domain = domain.name,
                                    session,
                                    "waiting for cleanup after session purge"
                                );
                                continue;
                            }
                            (domain.forget)(tx, session)?;
                            gone += 1;
                        }
                    }
                    Ok(gone)
                })
                .await?;
        }
        Ok(forgotten)
    }
}
