//! Scheduled resets after a restore of the main Store.
//!
//! A schedule is a row that goes before its reset is sent. A copy from before
//! that has the row again, and one that the owner cancelled or moved since. So
//! every schedule a restored Store holds is withdrawn, and the owner sets it
//! again if it is still wanted.
use anyhow::{Context as _, Result};

use super::{StorageBackend, Store, sql};
use crate::file_origin::DataFile;

/// The last restore of the main Store that the schedules have dealt with.
const DEALT_WITH: &str = "reset_schedules:restore";
const MESSAGE: &str =
    "The database was restored from a backup; the scheduled reset was withdrawn, none was sent.";
/// A named account's schedule is logged under its lane, like its resets.
const WITHDRAW: [&str; 2] = [
    "DELETE FROM provider_account_reset_schedules \
     RETURNING 'account-' || account_id, idempotency_key",
    "DELETE FROM scheduled_provider_actions RETURNING provider, idempotency_key",
];
const LOG: &str = "INSERT INTO provider_action_logs \
     (provider, action, trigger, status, phase, message, idempotency_suffix, created_at_ms) \
     VALUES ($1, 'rate_limit_reset', 'scheduled', 'cancelled', 'timer', $2, $3, $4)";

macro_rules! withdraw {
    ($tx:ident, $now_ms:expr) => {{
        let mut lanes = Vec::new();
        for statement in WITHDRAW {
            let rows: Vec<(String, String)> = sql::query_as(statement).fetch_all(&mut *$tx).await?;
            for (lane, key) in rows {
                let start = key.char_indices().rev().nth(7).map_or(0, |(at, _)| at);
                sql::query(LOG)
                    .bind(&lane)
                    .bind(MESSAGE)
                    .bind(&key[start..])
                    .bind($now_ms)
                    .execute(&mut *$tx)
                    .await?;
                lanes.push(lane);
            }
        }
        lanes
    }};
}

impl Store {
    /// Withdraw every scheduled reset unsent if this Store was restored since
    /// this was last done, all in one transaction. For the start, before a timer
    /// runs. A Store whose file nobody observed counts as restored. Returns the
    /// lanes of the withdrawn schedules.
    pub async fn withdraw_resets_after_restore(&self, now_ms: i64) -> Result<Vec<String>> {
        match &self.backend {
            // Its file is never observed, so there is nothing to compare.
            StorageBackend::Postgres(db) => {
                let mut tx = sql::begin(&db.pool).await?;
                let lanes = withdraw!(tx, now_ms);
                sql::commit(tx).await?;
                Ok(lanes)
            }
            StorageBackend::Sqlite(db) => {
                let mut tx = sql::immediate(&db.pool, "settings::withdraw_resets").await?;
                let dealt: Option<String> =
                    sql::query_scalar("SELECT value FROM settings WHERE key = $1")
                        .bind(DEALT_WITH)
                        .fetch_optional(&mut *tx)
                        .await?;
                let dealt = dealt.map(|epoch| epoch.parse()).transpose();
                let dealt = dealt.context("read the restore the resets have dealt with")?;
                if !self.origins.restored_since(DataFile::Main, dealt) {
                    sql::rollback(tx).await?;
                    return Ok(Vec::new());
                }
                let lanes = withdraw!(tx, now_ms);
                match self.origins.last_restore(DataFile::Main) {
                    Some(Some(epoch)) => {
                        sql::query(
                            "INSERT INTO settings(key, value, updated_at_ms) VALUES ($1, $2, $3) \
                             ON CONFLICT(key) DO UPDATE SET value = excluded.value, \
                             updated_at_ms = excluded.updated_at_ms",
                        )
                        .bind(DEALT_WITH)
                        .bind(epoch.to_string())
                        .bind(now_ms)
                        .execute(&mut *tx)
                        .await?;
                    }
                    // The file knows of no restore, so neither must this.
                    Some(None) => {
                        sql::query("DELETE FROM settings WHERE key = $1")
                            .bind(DEALT_WITH)
                            .execute(&mut *tx)
                            .await?;
                    }
                    // Not observed: the next start is as uncertain as this one.
                    None => {}
                }
                sql::commit(tx).await?;
                Ok(lanes)
            }
        }
    }
}
