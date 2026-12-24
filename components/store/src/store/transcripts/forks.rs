//! The rows that a fork shows of its parents, when the ledger keeps them.
//!
//! The main Store records a fork, and the ledger holds its rows. The hold comes
//! first, so a recorded fork always has them. When a fork goes, the main Store
//! forgets it first. A crash in between leaves a hold that nobody needs, and the
//! next [`Store::settle_fork_holds`] removes it.

use std::collections::{BTreeSet, HashSet};
use std::pin::Pin;
use std::sync::OnceLock;

use anyhow::{Context as _, Result, ensure};

use super::{StorageBackend, Store, has_transcripts, sql};
use crate::store::session_lineage::{LineageEdge, MAX_MATERIALIZED_HOPS};

/// Rows that a new fork is about to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    pub session_id: String,
    /// The fork that shows them already, when the new one is a fork of it. Its
    /// rows can be older than the last Clear of `session_id`.
    pub through: Option<String>,
    pub before: u64,
}

pub type Changed = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

/// The ledger, as far as forks and purges change it.
pub trait ForkRows: Send + Sync {
    /// Hold all of these rows for the fork, or none. A repeated one stays.
    fn hold(&self, fork_id: String, holds: Vec<Hold>) -> Changed;
    /// The fork no longer reads any row of the session.
    fn release(&self, session_id: String, fork_id: String) -> Changed;
    /// The session was purged. Delete it with every row that no fork reads.
    fn forget(&self, session_id: String) -> Changed;
}

#[derive(Default)]
pub(super) struct Holds {
    pub(super) ledger: OnceLock<Box<dyn ForkRows>>,
    /// From the hold to the record of a fork, and while holds are compared with
    /// the records.
    pub(super) changing: tokio::sync::Mutex<()>,
}

/// A fork that the main Store is about to record.
pub(in crate::store) struct Held<'a> {
    _changing: Option<tokio::sync::MutexGuard<'a, ()>>,
}

impl Store {
    /// Let forks hold rows in the ledger. Until then no session of the ledger
    /// can get a new one.
    pub fn hold_fork_rows_in(&self, ledger: impl ForkRows + 'static) {
        if let Some(home) = self.transcripts.0.get()
            && home.forks.ledger.set(Box::new(ledger)).is_err()
        {
            tracing::error!("the ledger for the rows of forks is already known");
        }
    }

    /// Hold every row that the fork of `edge` will show, before the edge is
    /// recorded. Keep the answer until it is. Does nothing for rows in the main
    /// Store.
    pub(in crate::store) async fn hold_for_fork(&self, edge: &LineageEdge) -> Result<Held<'_>> {
        let home = self.transcripts.0.get();
        let Some(home) = home.filter(|_| matches!(self.backend, StorageBackend::Sqlite(_))) else {
            return Ok(Held { _changing: None });
        };
        let changing = home.forks.changing.lock().await;
        let holds = self.rows_of_fork(edge).await?;
        if !holds.is_empty() {
            let ledger = home.forks.ledger.get();
            let ledger = ledger.context("transcript_unavailable: the ledger is not open yet")?;
            ledger.hold(edge.child_session_id.clone(), holds).await?;
        }
        Ok(Held {
            _changing: Some(changing),
        })
    }

    /// The rows of the parent, and those that the parent itself shows as a fork,
    /// as far as the ledger keeps them.
    async fn rows_of_fork(&self, edge: &LineageEdge) -> Result<Vec<Hold>> {
        let shows = |edge: &LineageEdge| {
            !edge.display_detached && edge.segment_id.is_none() && edge.before_seq > 0
        };
        let mut holds = Vec::new();
        if edge.display_detached {
            return Ok(holds);
        }
        if shows(edge) && self.transcript_marked(&edge.parent_session_id).await? {
            let clears = self.pending_clear(&edge.parent_session_id).await?;
            ensure!(clears.is_none(), "the conversation is being cleared; retry");
            holds.push(Hold {
                session_id: edge.parent_session_id.clone(),
                through: None,
                before: edge.before_seq,
            });
        }
        // The same hops that the edge gets when it is recorded.
        let above = self.child_display_lineage(&edge.parent_session_id).await?;
        let above = above.hops.into_iter();
        let mut seen = HashSet::from([
            edge.child_session_id.clone(),
            edge.parent_session_id.clone(),
        ]);
        for hop in above.take(usize::try_from(MAX_MATERIALIZED_HOPS.saturating_sub(1))?) {
            if !seen.insert(hop.parent_session_id.clone()) {
                break;
            }
            if shows(&hop) && self.transcript_marked(&hop.parent_session_id).await? {
                holds.push(Hold {
                    session_id: hop.parent_session_id,
                    through: Some(edge.parent_session_id.clone()),
                    before: hop.before_seq,
                });
            }
        }
        Ok(holds)
    }

    /// Remove every hold whose fork the main Store does not record, or only that
    /// of `fork`. Call it for all at start, after the ledger is open. Repeating
    /// it does no harm.
    pub async fn settle_fork_holds(&self, fork: Option<&str>) -> Result<usize> {
        let (StorageBackend::Sqlite(db), Some(home)) = (&self.backend, self.transcripts.0.get())
        else {
            return Ok(0);
        };
        let Some(ledger) = home.forks.ledger.get() else {
            return Ok(0);
        };
        let _changing = home.forks.changing.lock().await;
        let held: Vec<(String, String)> = {
            let mut tx = sql::begin(&home.pool).await.context("open the ledger")?;
            if !has_transcripts(&mut tx).await? {
                return Ok(0);
            }
            sql::query_as(
                "SELECT f.session_id, f.fork_id FROM core_transcript_forks f \
                 JOIN core_transcript_sessions s ON s.session_id = f.session_id \
                 WHERE NOT s.importing AND ($1 IS NULL OR f.fork_id = $1)",
            )
            .bind(fork)
            .fetch_all(&mut *tx)
            .await
            .context("list the rows held for forks")?
        };
        if held.is_empty() {
            return Ok(0);
        }
        let recorded: BTreeSet<(String, String)> = sql::query_as::<_, (String, String)>(
            "SELECT parent_session_id, child_session_id FROM session_lineage_edges \
             WHERE before_seq > 0 AND segment_id IS NULL AND NOT display_detached \
             AND child_session_id IN (SELECT id FROM sessions)",
        )
        .fetch_all(&db.pool)
        .await
        .context("list the recorded forks")?
        .into_iter()
        .collect();
        let mut released = 0;
        for (session, fork) in held {
            if recorded.contains(&(session.clone(), fork.clone())) {
                continue;
            }
            tracing::info!(%session, %fork, "no fork shows these rows any more");
            ledger.release(session, fork).await?;
            released += 1;
        }
        Ok(released)
    }

    /// The same after the main Store has forgotten a fork. What fails now is
    /// done at the next start.
    pub(in crate::store) async fn release_fork_rows(&self, fork: Option<&str>) {
        if let Err(error) = self.settle_fork_holds(fork).await {
            tracing::warn!(fork, error = %format!("{error:#}"), "rows are still held for a fork");
        }
    }
}
