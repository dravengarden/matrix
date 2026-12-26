//! What another domain may ask about the session that its rows belong to.
use std::collections::BTreeSet;

use anyhow::{Context as _, Result};
use sqlx::{Postgres, Sqlite, Transaction};

use super::{StorageBackend, Store, ledger_place::main, observed_sql as sql};

/// A session as its owner sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    /// Also while it is in the Trash.
    Live,
    /// Its row waits for the purge.
    Deleted,
    /// Never there, purged, or another owner's.
    Unknown,
}

/// Sessions without a row.
#[derive(Debug, Default)]
pub(in crate::store) struct Missing {
    /// The main Store has noted the purge.
    pub purged: Vec<String>,
    /// Nothing is known about them. The main Store can be an older copy.
    pub unknown: Vec<String>,
}

/// Whether a session has a row, and whether its purge is noted.
pub(in crate::store) const LOOK: &str = "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1), \
     EXISTS(SELECT 1 FROM session_purges WHERE session_id=$1)";

impl Missing {
    /// Add the answer of [`LOOK`].
    pub fn note(&mut self, session: String, found: (bool, bool)) {
        match found {
            (true, _) => {}
            (false, true) => self.purged.push(session),
            (false, false) => self.unknown.push(session),
        }
    }
}

impl Store {
    pub(in crate::store) async fn session_presence(
        &self,
        owner: &str,
        session: &str,
    ) -> Result<Presence> {
        macro_rules! deleted {
            ($db:expr, $column:literal) => {
                sql::query_scalar(concat!(
                    "SELECT ",
                    $column,
                    " IS NOT NULL FROM sessions WHERE id = $1 AND owner_user_id = $2"
                ))
                .bind(session)
                .bind(owner)
                .fetch_optional(&$db.pool)
                .await
            };
        }
        let deleted: Option<bool> = match &self.backend {
            StorageBackend::Postgres(db) => deleted!(db, "deleted_at"),
            StorageBackend::Sqlite(db) => deleted!(db, "deleted_at_ms"),
        }
        .context("read whether the session is there")?;
        Ok(match deleted {
            Some(false) => Presence::Live,
            Some(true) => Presence::Deleted,
            None => Presence::Unknown,
        })
    }

    /// Every session whose purge the main Store has noted.
    pub(in crate::store) async fn purged_sessions(&self) -> Result<BTreeSet<String>> {
        let query = "SELECT session_id FROM session_purges";
        let all: Vec<String> = main!(
            self,
            db,
            sql::query_scalar(query).fetch_all(&db.pool).await?
        );
        Ok(all.into_iter().collect())
    }

    /// Those of `sessions` that have no row. Not for use inside a transaction: it
    /// takes a connection of its own.
    pub(in crate::store) async fn missing_sessions(
        &self,
        sessions: Vec<String>,
    ) -> Result<Missing> {
        let mut missing = Missing::default();
        for session in sessions {
            let found = main!(
                self,
                db,
                sql::query_as(LOOK)
                    .bind(&session)
                    .fetch_one(&db.pool)
                    .await?
            );
            missing.note(session, found);
        }
        Ok(missing)
    }
}

/// Whether the session is live, and stays so until this transaction ends.
pub(in crate::store) async fn hold_live_pg(
    tx: &mut Transaction<'_, Postgres>,
    owner: &str,
    session: &str,
) -> Result<bool> {
    let found: Option<String> = sql::query_scalar(
        "SELECT id FROM sessions WHERE id = $1 AND owner_user_id = $2 AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(session)
    .bind(owner)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(found.is_some())
}

/// Like `hold_live_pg`. The transaction has the write lock of the database.
pub(in crate::store) async fn hold_live_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    owner: &str,
    session: &str,
) -> Result<bool> {
    let found: Option<String> = sql::query_scalar(
        "SELECT id FROM sessions WHERE id = $1 AND owner_user_id = $2 AND deleted_at_ms IS NULL",
    )
    .bind(session)
    .bind(owner)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(found.is_some())
}
