//! Widget transcript generations: Clear advances a session's generation in its
//! own transaction so widget writes and prompt queueings admitted before a
//! Clear are refused cleanly afterwards.
use super::super::Store;
use crate::store::observed_sql as sql;
use anyhow::Result;

/// Advance the session's transcript generation in Clear's transaction.
pub(super) const BUMP_GENERATION: &str = "INSERT INTO session_widget_clears (session_id, generation) VALUES ($1, 1)      ON CONFLICT (session_id) DO UPDATE SET generation = session_widget_clears.generation + 1";

/// Take the generation row's lock and return the current generation.
pub(super) const LOCK_GENERATION: &str = "INSERT INTO session_widget_clears (session_id, generation) VALUES ($1, 0)      ON CONFLICT (session_id) DO UPDATE SET generation = session_widget_clears.generation      RETURNING generation";

impl Store {
    /// The session's transcript generation: the number of Clears recorded
    /// since this table exists (0 without a row). Captured when a widget
    /// write is admitted.
    pub async fn session_widget_generation(&self, session_id: &str) -> Result<i64> {
        let sql = "SELECT generation FROM session_widget_clears WHERE session_id = $1";
        let row = sql::query_as::<_, (i64,)>(sql)
            .bind(session_id)
            .fetch_optional(&self.sqlite().pool)
            .await?;
        Ok(row.map_or(0, |(generation,)| generation))
    }

    /// The session's transcript generation once no transaction that may
    /// still advance it is in flight: the read takes the generation row's
    /// lock (waiting for a Clear that holds it to commit or roll back), so
    /// its answer tells a Clear whose commit reply was lost from one that
    /// never committed. `None` when the session no longer exists.
    ///
    /// # Errors
    /// The generation cannot be read.
    pub async fn settled_widget_generation(&self, session_id: &str) -> Result<Option<i64>> {
        const LOCK_IF_PRESENT: &str = "INSERT INTO session_widget_clears (session_id, generation)              SELECT $1, 0 WHERE EXISTS (SELECT 1 FROM sessions WHERE id = $1)              ON CONFLICT (session_id) DO UPDATE SET generation = session_widget_clears.generation              RETURNING generation";
        Ok({
            let mut tx = sql::begin(&self.sqlite().pool).await?;
            if let Some(begin) = None::<&str> {
                sql::query(begin).execute(&mut *tx).await?;
            }
            let generation: Option<(i64,)> = sql::query_as(LOCK_IF_PRESENT)
                .bind(session_id)
                .fetch_optional(&mut *tx)
                .await?;
            sql::commit(tx).await?;
            generation.map(|(generation,)| generation)
        })
    }
}
