//! Scheduled resets after a restore of the main Store.
//!
//! A schedule is a row that goes before its reset is sent. A copy from before
//! that has the row again, and one that the owner cancelled or moved since. So
//! every schedule a restored Store holds is withdrawn, and the owner sets it
//! again if it is still wanted.
//!
//! The timers run only in a process that made this check. Without it they stay
//! off and the schedules stay set, because nothing proves a restore either.
use std::sync::atomic::Ordering;

use anyhow::{Context as _, Result};

use super::{StorageBackend, Store, sql};
use crate::file_origin::DataFile;

/// The last restore of the main Store that the schedules have dealt with.
const DEALT_WITH: &str = "reset_schedules:restore";
const WITHDRAWN: &str =
    "The database was restored from a backup; the scheduled reset was withdrawn, none was sent.";
const FAILED: &str = "The check for a restored database failed. The reset stays scheduled, \
     but none is sent until the server has restarted and the check passes.";
const NOT_OBSERVED: &str = "The server could not tell whether its database was restored from a \
     backup. The reset stays scheduled, but none is sent until the server has restarted and can \
     tell.";

/// One line in the log of resets for each schedule. A named account's schedule
/// is logged under its lane, like its resets.
const LOG: [&str; 2] = [
    "INSERT INTO provider_action_logs \
     (provider, action, trigger, status, phase, message, idempotency_suffix, created_at_ms) \
     SELECT 'account-' || account_id, 'rate_limit_reset', 'scheduled', $1, 'timer', $2, \
     substr(idempotency_key, -8), $3 FROM provider_account_reset_schedules RETURNING provider",
    "INSERT INTO provider_action_logs \
     (provider, action, trigger, status, phase, message, idempotency_suffix, created_at_ms) \
     SELECT provider, 'rate_limit_reset', 'scheduled', $1, 'timer', $2, \
     substr(idempotency_key, -8), $3 FROM scheduled_provider_actions RETURNING provider",
];
const WITHDRAW: [&str; 2] = [
    "DELETE FROM provider_account_reset_schedules",
    "DELETE FROM scheduled_provider_actions",
];

async fn log(
    tx: &mut ::sqlx::SqliteConnection,
    (status, message): (&str, &str),
    now_ms: i64,
) -> Result<Vec<String>> {
    let mut lanes = Vec::new();
    for statement in LOG {
        let logged: Vec<String> = sql::query_scalar(statement)
            .bind(status)
            .bind(message)
            .bind(now_ms)
            .fetch_all(&mut *tx)
            .await?;
        lanes.extend(logged);
    }
    Ok(lanes)
}

impl Store {
    /// Withdraw every scheduled reset unsent if this Store was restored since
    /// this was last done. For the start, before [`Self::reset_timers_may_run`]
    /// is asked. Returns the lanes of the withdrawn schedules.
    ///
    /// Never stops the start: if the check fails, or nobody observed the file,
    /// the schedules stay, the timers stay off and each schedule says so in the
    /// log of resets.
    pub async fn withdraw_resets_after_restore(&self, now_ms: i64) -> Vec<String> {
        let message = match self.withdraw_restored_resets(now_ms).await {
            Ok(Some(lanes)) => {
                self.reset_timers.store(true, Ordering::Release);
                return lanes;
            }
            Ok(None) => {
                tracing::error!("scheduled resets are off: the main Store was not observed");
                NOT_OBSERVED
            }
            Err(error) => {
                let error = format!("{error:#}");
                tracing::error!(error, "scheduled resets are off: the restore check failed");
                FAILED
            }
        };
        if let Err(error) = self.log_stopped_resets(message, now_ms).await {
            let error = format!("{error:#}");
            tracing::error!(error, "the stopped resets are not in the log of resets");
        }
        Vec::new()
    }

    /// Whether this process made the check, so that a timer may send resets.
    #[must_use]
    pub fn reset_timers_may_run(&self) -> bool {
        self.reset_timers.load(Ordering::Acquire)
    }

    /// `None` if the file should have been observed and was not.
    async fn withdraw_restored_resets(&self, now_ms: i64) -> Result<Option<Vec<String>>> {
        // Nobody can observe PostgreSQL, and a Store in memory has no copy.
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(Some(Vec::new()));
        };
        if db.durable_database_path().is_none() {
            return Ok(Some(Vec::new()));
        }
        let Some(last_restore) = self.origins.last_restore(DataFile::Main) else {
            return Ok(None);
        };
        let mut tx = sql::immediate(&db.pool, "settings::withdraw_resets").await?;
        let dealt: Option<String> = sql::query_scalar("SELECT value FROM settings WHERE key = $1")
            .bind(DEALT_WITH)
            .fetch_optional(&mut *tx)
            .await?;
        let dealt = dealt.map(|epoch| epoch.parse()).transpose();
        let dealt = dealt.context("read the restore the resets have dealt with")?;
        if !self.origins.restored_since(DataFile::Main, dealt) {
            sql::rollback(tx).await?;
            return Ok(Some(Vec::new()));
        }
        let lanes = log(&mut tx, ("cancelled", WITHDRAWN), now_ms).await?;
        for statement in WITHDRAW {
            sql::query(statement).execute(&mut *tx).await?;
        }
        if let Some(epoch) = last_restore {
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
        } else {
            // The file knows of no restore, so neither must this.
            sql::query("DELETE FROM settings WHERE key = $1")
                .bind(DEALT_WITH)
                .execute(&mut *tx)
                .await?;
        }
        sql::commit(tx).await?;
        Ok(Some(lanes))
    }

    async fn log_stopped_resets(&self, message: &str, now_ms: i64) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(());
        };
        let mut tx = sql::immediate(&db.pool, "settings::stopped_resets").await?;
        log(&mut tx, ("failed", message), now_ms).await?;
        Ok(sql::commit(tx).await?)
    }
}
