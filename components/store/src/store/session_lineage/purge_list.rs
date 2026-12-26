//! Every moved domain that has rows of sessions, and what a purge does with them.
//!
//! The rows of a session that its actor has go in the commit that decides the purge, with
//! [`forget`]. Those of any other session go once the main Store has noted its purge: that
//! commit comes first, and [`Store::forget_purged_session_rows`] does the rest, also after
//! a crash. Transcripts and work are not here. They have passes of their own.
use std::collections::BTreeSet;

use anyhow::{Context as _, Result};
use futures::future::BoxFuture;
use tokio::task::spawn_blocking;

use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger, WriteClass},
    file_origin::has_table,
    session_rows::{self, SessionTables},
    store::{
        Store,
        by_session::{self, SessionDomain},
        ledger_place::{Domain, Source, copies, has},
        session_lineage::moved_purge::birth,
    },
};

mod reached;
pub(in crate::store) use reached::{listed, reached};

/// A domain with rows of sessions. It has to be in [`DOMAINS`], or it does not move.
pub(in crate::store) trait SessionRows: Domain {
    /// Every session that has rows here, each once.
    fn sessions(db: &Connection) -> Result<Vec<String>>;
    /// Remove what only this session has. A row that another one shares stays, or loses
    /// the reference. Repeating it changes nothing. What is still open has to refuse the
    /// purge before, and never ends here.
    fn forget(tx: &CoreTx<'_, Self>, session: &str) -> Result<()>;
}

/// Its ledger, and the domain does not move as long as the first is held.
type Open<'a> = (Box<dyn Send + 'a>, Ledger);

type ClearMarks = for<'a> fn(&'a Store, &'a BTreeSet<String>) -> BoxFuture<'a, Result<()>>;

struct Entry {
    name: &'static str,
    open: fn(&Store) -> Option<Open<'_>>,
    sessions: fn(&Connection) -> Result<Vec<String>>,
    forget: fn(&CoreTx<'_, SessionTables>, &str) -> Result<()>,
    /// Each session has marks of its own in the main Store, see `by_session`.
    marks: Option<ClearMarks>,
    #[cfg(test)]
    part: fn() -> &'static str,
}

/// Add a domain with `entry::<ItsTables>()`, and one whose sessions move one by one with
/// `one_by_one::<ItsTables>()`.
// account_registry stays out. provider_account_stops and provider_account_agent_stops
// belong to revocation operations, even after their sessions go. The shared copy
// purge removes session details from the private before-choice files.
static DOMAINS: &[Entry] = &[
    entry::<crate::store::retained_settings::Tables>(),
    entry::<crate::store::session_widgets::home::WidgetTables>(),
    one_by_one::<crate::store::subagent_events::home::Observations>(),
    one_by_one::<crate::store::small_homes::Assignments>(),
    one_by_one::<crate::store::session_context_home::ContextTables>(),
    entry::<crate::store::swarm_workers::Workers>(),
    // core_outbox_intents by session, core_outbox_routes by parent or delegated child.
    entry::<crate::store::task_notifications::outbox::Outbox>(),
    #[cfg(test)]
    entry::<crate::store::ledger_place::model_tests::ModelTables>(),
    #[cfg(test)]
    one_by_one::<crate::store::by_session::model_tests::NoteTables>(),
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
            Some((Box::new(source), place.opened()?))
        },
        sessions: |db| {
            if has::<D>(db)? {
                D::sessions(db)
            } else {
                Ok(Vec::new())
            }
        },
        forget: |tx, session| {
            if has::<D>(tx)? {
                D::forget(&tx.of::<D>(), session)?;
            }
            Ok(())
        },
        marks: None,
        #[cfg(test)]
        part: std::any::type_name::<D>,
    }
}

const fn one_by_one<D: SessionDomain>() -> Entry {
    Entry {
        name: D::NAME,
        open: |store| {
            let (turn, ledger) = store.moved.by_session.open()?;
            Some((Box::new(turn), ledger))
        },
        sessions: |db| by_session::sessions(db, D::NAME),
        forget: |tx, session| by_session::forget(&tx.of::<D>(), session),
        marks: Some(|store, gone| Box::pin(store.forget_session_marks::<D>(gone))),
        #[cfg(test)]
        part: std::any::type_name::<D>,
    }
}

/// The name and the type of every part whose sessions move one by one.
#[cfg(test)]
pub(in crate::store) fn one_by_one_parts() -> Vec<(&'static str, &'static str)> {
    let parts = DOMAINS.iter().filter(|domain| domain.marks.is_some());
    let parts = parts.map(|domain| (domain.name, (domain.part)()));
    parts
        .map(|(name, part)| (name, part.rsplit("::").next().unwrap_or(part)))
        .collect()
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
        self.forget_purged_rows(true).await
    }

    /// Before a domain opens or returns, the ledger must be clean even when
    /// a saved choice needs a person's attention. The full purge reports it.
    pub(in crate::store) async fn forget_purged_ledger_rows(&self) -> Result<usize> {
        self.forget_purged_rows(false).await
    }

    async fn forget_purged_rows(&self, include_copies: bool) -> Result<usize> {
        if self.every_session_held().is_some() {
            // This main Store is perhaps not the one that belongs to the ledger.
            return Ok(0);
        }
        let forgotten = self.forget_purged_in_domains().await;
        let births = self.forget_purged_births().await;
        if !include_copies {
            // Digests that stay for now keep no domain closed. The next pass tries again.
            if let Err(error) = births {
                let error = format!("{error:#}");
                tracing::warn!(
                    error,
                    "a domain opens or returns before old creation keys are clean"
                );
            }
            return forgotten;
        }
        let forgotten = births.and(forgotten);
        // Whatever a person has left between the files keeps no row in the ledger.
        self.forget_purged_in_copies().await.and(forgotten)
    }

    /// What stops one session or one domain does not stop the others. The last error comes
    /// back once all of them had their turn.
    async fn forget_purged_in_domains(&self) -> Result<usize> {
        let (mut forgotten, mut failed) = (0, None);
        for domain in DOMAINS {
            let done = self.forget_purged_in(domain, &mut forgotten).await;
            failed = done.err().or(failed);
        }
        failed.map_or(Ok(forgotten), Err)
    }

    async fn forget_purged_in(&self, domain: &'static Entry, forgotten: &mut usize) -> Result<()> {
        let Some((_stay, ledger)) = (domain.open)(self) else {
            return Ok(());
        };
        let look = ledger.clone();
        let mut sessions = spawn_blocking(move || look.read(domain.sessions)).await??;
        if domain.marks.is_some() {
            sessions.extend(self.marked_sessions(domain.name).await?);
            sessions.sort_unstable();
            sessions.dedup();
        }
        let missing = self.missing_sessions(sessions).await?;
        if !missing.unknown.is_empty() {
            tracing::warn!(
                domain = domain.name,
                sessions = missing.unknown.len(),
                "the ledger has rows of sessions that are missing without a purge; they stay"
            );
        }
        let (mut gone, mut failed) = (BTreeSet::new(), None);
        for session in missing.purged {
            let id = session.clone();
            // Each in its own commit, or one that is refused would keep the rows of all.
            let done = ledger
                .core::<SessionTables, _>(WriteClass::Control, move |tx| {
                    let goes = !lives_here(tx, &id)?;
                    if goes {
                        (domain.forget)(tx, &id)?;
                    }
                    Ok(goes)
                })
                .await;
            match done {
                Ok(true) => {
                    gone.insert(session);
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(
                        domain = domain.name,
                        session,
                        error = %format_args!("{error:#}"),
                        "the rows of a purged session stay in the ledger for now"
                    );
                    failed = Some(error);
                }
            }
        }
        *forgotten += gone.len();
        if let Some(clear) = domain.marks
            && !gone.is_empty()
        {
            // Only now, or the rest in the ledger would look like that of another line.
            clear(self, &gone).await?;
        }
        failed.map_or(Ok(()), Err)
    }

    /// The digests in the creation keys of sessions that went back and were purged there.
    async fn forget_purged_births(&self) -> Result<()> {
        let Some(ledger) = self.moved.sessions.ledger() else {
            return Ok(());
        };
        let look = ledger.clone();
        let sessions = spawn_blocking(move || look.read(birth::with_digests)).await??;
        let purged = self
            .missing_sessions(sessions.into_iter().collect())
            .await?;
        if purged.purged.is_empty() {
            return Ok(());
        }
        let count = purged.purged.len();
        ledger
            .core::<SessionTables, _>(WriteClass::Control, move |tx| {
                for session in &purged.purged {
                    if !lives_here(tx, session)? {
                        birth::forget(tx, session)?;
                    }
                }
                Ok(())
            })
            .await
            .with_context(|| format!("{count} old creation keys keep their digests for now"))
    }

    /// Remove the purged sessions from what a person can still read of earlier choices,
    /// and each file whose time is over.
    async fn forget_purged_in_copies(&self) -> Result<()> {
        let Some(home) = self.moved.directory.get().cloned() else {
            return Ok(());
        };
        let now = chrono::Utc::now().timestamp_millis();
        let (files, mut failed) = spawn_blocking(move || copies::end_copies(&home, now)).await??;
        if files.is_empty() {
            return failed.map_or(Ok(()), Err);
        }
        let purged = self.purged_sessions().await?;
        for (path, words) in files {
            let named = words.into_iter().filter(|word| purged.contains(word));
            // One that has a row again is not gone.
            let gone = self.missing_sessions(named.collect()).await?.purged;
            if !gone.is_empty() {
                let gone = gone.into_iter().collect();
                let forget = move || copies::forget_in_copy(&path, &gone);
                if let Err(error) = spawn_blocking(forget).await? {
                    failed = Some(error);
                }
            }
        }
        failed.map_or(Ok(()), Err)
    }
}
