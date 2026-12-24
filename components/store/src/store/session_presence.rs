//! What another domain may ask about the session that its rows belong to.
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

    /// Those of `sessions` that have no row.
    pub(in crate::store) async fn missing_sessions(
        &self,
        sessions: Vec<String>,
    ) -> Result<Missing> {
        const LOOK: &str = "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1), \
             EXISTS(SELECT 1 FROM session_purges WHERE session_id=$1)";
        let mut missing = Missing::default();
        for session in sessions {
            let (exists, purged): (bool, bool) = main!(
                self,
                db,
                sql::query_as(LOOK)
                    .bind(&session)
                    .fetch_one(&db.pool)
                    .await?
            );
            match (exists, purged) {
                (true, _) => {}
                (false, true) => missing.purged.push(session),
                (false, false) => missing.unknown.push(session),
            }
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
