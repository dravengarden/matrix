//! The resets that the Service's own logins are scheduled for, and the log of all
//! resets. No other domain writes these tables, and the schedules of named accounts
//! ([`super::account_reset_schedules`]) are logged here too.
//!
//! A schedule is taken away before its reset is sent, by its key. Whoever removes
//! the row sends, so nothing is sent twice.
//!
//! Service collector lanes are Service-wide; a named account's lane
//! (`account-<id>`) is visible only to its owner. That filter runs in SQL, before
//! the row limit, so another owner's rows can never displace or reveal the caller's.
use super::{
    DiagnosticLogDetail, DiagnosticLogSection, PostgresStorage, SqliteStorage, StorageBackend,
    Store, diagnostic_field, diagnostic_title, optional_diagnostic_field,
};
use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};

#[derive(Debug, Clone, serde::Serialize)]
pub struct ScheduledProviderAction {
    pub fire_at_ms: i64,
    pub idempotency_key: String,
    pub attempt_count: i32,
    pub next_attempt_at_ms: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProviderActionLog {
    pub id: i64,
    pub provider: String,
    pub action: String,
    pub trigger: String,
    pub status: String,
    pub phase: String,
    pub message: String,
    pub credit_id: Option<String>,
    pub idempotency_suffix: Option<String>,
    pub created_at_ms: i64,
}

type Row = (
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    i64,
);

const COLUMNS: &str = "SELECT id, provider, action, trigger, status, phase, message, credit_id, \
     idempotency_suffix, created_at_ms FROM provider_action_logs";

fn into_log(row: Row) -> ProviderActionLog {
    ProviderActionLog {
        id: row.0,
        provider: row.1,
        action: row.2,
        trigger: row.3,
        status: row.4,
        phase: row.5,
        message: row.6,
        credit_id: row.7,
        idempotency_suffix: row.8,
        created_at_ms: row.9,
    }
}

impl ProviderActionLog {
    pub(super) fn into_diagnostic(self, id: &str) -> DiagnosticLogDetail {
        let mut fields = vec![
            diagnostic_field("Log ID", id, true),
            diagnostic_field("Provider", self.provider.clone(), false),
            diagnostic_field("Action", self.action.clone(), false),
            diagnostic_field("Trigger", self.trigger, false),
            diagnostic_field("Status", self.status, false),
            diagnostic_field("Phase", self.phase, false),
        ];
        optional_diagnostic_field(&mut fields, "Credit ID", self.credit_id, true);
        let suffix = self.idempotency_suffix;
        optional_diagnostic_field(&mut fields, "Idempotency suffix", suffix, true);
        DiagnosticLogDetail {
            id: id.to_owned(),
            kind: "automation".to_owned(),
            occurred_at_ms: self.created_at_ms,
            title: format!(
                "{} {}",
                diagnostic_title(&self.provider),
                self.action.replace('_', " ")
            ),
            summary: self.message,
            sections: vec![DiagnosticLogSection {
                title: "Automation".to_owned(),
                fields,
            }],
            evidence: None,
        }
    }
}

macro_rules! shared_impl {
    ($backend:ty) => {
        impl $backend {
            /// A Service-lane row, for the Service-wide diagnostics view.
            pub(super) async fn service_action_log(
                &self,
                id: i64,
            ) -> Result<Option<ProviderActionLog>> {
                let row: Option<Row> = sql::query_as(&format!(
                    "{COLUMNS} WHERE id = $1 AND provider NOT LIKE 'account-%'"
                ))
                .bind(id)
                .fetch_optional(&self.pool)
                .await
                .context("load automation diagnostic detail")?;
                Ok(row.map(into_log))
            }
        }
    };
}

shared_impl!(PostgresStorage);
shared_impl!(SqliteStorage);

impl SqliteStorage {
    /// The newest Service-lane rows only, for the Service-wide diagnostics
    /// view; named-account lanes belong to their owners' usage logs.
    pub(super) async fn service_action_logs(&self) -> Result<Vec<ProviderActionLog>> {
        let rows: Vec<Row> = sql::query_as(&format!(
            "{COLUMNS} WHERE provider NOT LIKE 'account-%' \
             ORDER BY created_at_ms DESC, id DESC LIMIT 200"
        ))
        .fetch_all(&self.pool)
        .await
        .context("list Service provider action logs")?;
        Ok(rows.into_iter().map(into_log).collect())
    }
}

pub(super) fn ensure_reset_provider(provider: &str) -> Result<()> {
    anyhow::ensure!(
        (1..=64).contains(&provider.len())
            && provider
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            && !provider.starts_with('-')
            && !provider.ends_with('-')
            && !provider.contains("--"),
        "invalid reset provider id"
    );
    Ok(())
}

/// The same statement on either backend.
macro_rules! on_backend {
    ($store:expr, $db:ident => $run:expr) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $run,
            StorageBackend::Sqlite($db) => $run,
        }
    };
}

impl Store {
    /// Schedule the lane's reset, in place of an earlier one.
    pub async fn upsert_provider_reset(
        &self,
        provider: &str,
        fire_at_ms: i64,
        idempotency_key: &str,
    ) -> Result<()> {
        ensure_reset_provider(provider)?;
        on_backend!(self, db => sql::query(
            "INSERT INTO scheduled_provider_actions (provider, action, fire_at_ms, idempotency_key)              VALUES ($1, 'rate_limit_reset', $2, $3)              ON CONFLICT (provider) DO UPDATE SET action = excluded.action,              fire_at_ms = excluded.fire_at_ms, idempotency_key = excluded.idempotency_key,              attempt_count = 0, next_attempt_at_ms = excluded.fire_at_ms",
        )
        .bind(provider)
        .bind(fire_at_ms)
        .bind(idempotency_key)
        .execute(&db.pool)
        .await
        .map(|_| ()))
        .with_context(|| format!("UPSERT scheduled {provider} reset"))
    }

    pub async fn load_provider_reset(
        &self,
        provider: &str,
    ) -> Result<Option<ScheduledProviderAction>> {
        ensure_reset_provider(provider)?;
        let row: Option<(i64, String, i32, Option<i64>)> = on_backend!(self, db => sql::query_as(
            "SELECT fire_at_ms, idempotency_key, attempt_count, next_attempt_at_ms              FROM scheduled_provider_actions              WHERE provider = $1 AND action = 'rate_limit_reset'",
        )
        .bind(provider)
        .fetch_optional(&db.pool)
        .await)
        .with_context(|| format!("SELECT scheduled {provider} reset"))?;
        Ok(row.map(
            |(fire_at_ms, idempotency_key, attempt_count, next_attempt_at_ms)| {
                ScheduledProviderAction {
                    fire_at_ms,
                    idempotency_key,
                    attempt_count,
                    next_attempt_at_ms: next_attempt_at_ms.unwrap_or(fire_at_ms),
                }
            },
        ))
    }

    /// Count a failure that sent nothing, and try again later.
    pub async fn defer_provider_reset(
        &self,
        provider: &str,
        idempotency_key: &str,
        next_attempt_at_ms: i64,
    ) -> Result<()> {
        ensure_reset_provider(provider)?;
        on_backend!(self, db => sql::query(
            "UPDATE scheduled_provider_actions SET attempt_count = attempt_count + 1,              next_attempt_at_ms = $3 WHERE provider = $1 AND action = 'rate_limit_reset'              AND idempotency_key = $2",
        )
        .bind(provider)
        .bind(idempotency_key)
        .bind(next_attempt_at_ms)
        .execute(&db.pool)
        .await
        .map(|_| ()))
        .with_context(|| format!("defer scheduled {provider} reset"))
    }

    pub async fn delete_provider_reset(&self, provider: &str) -> Result<()> {
        ensure_reset_provider(provider)?;
        on_backend!(self, db => sql::query(
            "DELETE FROM scheduled_provider_actions WHERE provider = $1",
        )
        .bind(provider)
        .execute(&db.pool)
        .await
        .map(|_| ()))
        .with_context(|| format!("DELETE scheduled {provider} reset"))
    }

    /// Remove exactly this schedule: true only for the one caller that did.
    pub async fn claim_provider_reset(
        &self,
        provider: &str,
        idempotency_key: &str,
    ) -> Result<bool> {
        ensure_reset_provider(provider)?;
        on_backend!(self, db => sql::query(
            "DELETE FROM scheduled_provider_actions WHERE provider = $1 AND idempotency_key = $2",
        )
        .bind(provider)
        .bind(idempotency_key)
        .execute(&db.pool)
        .await
        .map(|done| done.rows_affected() == 1))
        .with_context(|| format!("claim scheduled {provider} reset"))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn append_provider_action_log(
        &self,
        provider: &str,
        trigger: &str,
        status: &str,
        phase: &str,
        message: &str,
        credit_id: Option<&str>,
        idempotency_key: Option<&str>,
        created_at_ms: i64,
    ) -> Result<()> {
        ensure_reset_provider(provider)?;
        // Only the end of the key.
        let suffix = idempotency_key.map(|key| {
            let skipped = key.chars().count().saturating_sub(8);
            key.chars().skip(skipped).collect::<String>()
        });
        on_backend!(self, db => sql::query(
            "INSERT INTO provider_action_logs              (provider, action, trigger, status, phase, message, credit_id, idempotency_suffix, created_at_ms)              VALUES ($1, 'rate_limit_reset', $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(provider)
        .bind(trigger)
        .bind(status)
        .bind(phase)
        .bind(message)
        .bind(credit_id)
        .bind(suffix)
        .bind(created_at_ms)
        .execute(&db.pool)
        .await
        .map(|_| ()))
        .context("append provider action log")
    }

    /// The newest `limit` rows of all lanes.
    pub async fn provider_action_logs(&self, limit: i64) -> Result<Vec<ProviderActionLog>> {
        let query = format!("{COLUMNS} ORDER BY created_at_ms DESC, id DESC LIMIT $1");
        let limit = limit.clamp(1, 200);
        let rows: Vec<Row> = on_backend!(self, db => sql::query_as(&query)
            .bind(limit)
            .fetch_all(&db.pool)
            .await)
        .context("list provider action logs")?;
        Ok(rows.into_iter().map(into_log).collect())
    }

    /// The newest `limit` rows of Service lanes and of `lanes` (the caller's
    /// own named-account lanes).
    pub async fn visible_provider_action_logs(
        &self,
        limit: i64,
        lanes: &[String],
    ) -> Result<Vec<ProviderActionLog>> {
        let lanes = serde_json::to_string(lanes)?;
        let limit = limit.clamp(1, 200);
        let rows: Vec<Row> = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as(&format!(
                    "{COLUMNS} WHERE provider NOT LIKE 'account-%' \
                     OR provider IN (SELECT jsonb_array_elements_text($1::jsonb)) \
                     ORDER BY created_at_ms DESC, id DESC LIMIT $2"
                ))
                .bind(&lanes)
                .bind(limit)
                .fetch_all(&db.pool)
                .await
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as(&format!(
                    "{COLUMNS} WHERE provider NOT LIKE 'account-%' \
                     OR provider IN (SELECT value FROM json_each(?1)) \
                     ORDER BY created_at_ms DESC, id DESC LIMIT ?2"
                ))
                .bind(&lanes)
                .bind(limit)
                .fetch_all(&db.pool)
                .await
            }
        }
        .context("list visible provider action logs")?;
        Ok(rows.into_iter().map(into_log).collect())
    }

    /// Cancel every pending Service reset of a retired card lane, each with
    /// its audit row in the same transaction, so a rolled-back Controller can
    /// never fire one. Returns the lanes it cancelled. Idempotent.
    pub async fn cancel_retired_resets(
        &self,
        lanes: &[String],
        now_ms: i64,
    ) -> Result<Vec<String>> {
        macro_rules! cancel {
            ($db:expr, $lane:expr) => {async {
                let mut tx = sql::begin(&$db.pool).await?;
                let deleted = sql::query("DELETE FROM scheduled_provider_actions WHERE provider=$1")
                    .bind($lane)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
                if deleted > 0 {
                    sql::query(
                        "INSERT INTO provider_action_logs (provider,action,trigger,status,phase,message,created_at_ms) \
                         VALUES ($1,'rate_limit_reset','scheduled','cancelled','timer',$2,$3)",
                    )
                    .bind($lane)
                    .bind("Scheduled reset cancelled: the legacy default card is retired")
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                }
                sql::commit(tx).await?;
                anyhow::Ok(deleted > 0)
            }.await};
        }
        // Every lane is attempted; any failure fails the whole call.
        let (mut cancelled, mut failed) = (Vec::new(), Vec::new());
        for lane in lanes {
            let done = match &self.backend {
                StorageBackend::Postgres(db) => cancel!(db, lane),
                StorageBackend::Sqlite(db) => cancel!(db, lane),
            };
            match done {
                Ok(true) => cancelled.push(lane.clone()),
                Ok(false) => {}
                Err(error) => failed.push(format!("{lane}: {error:#}")),
            }
        }
        anyhow::ensure!(
            failed.is_empty(),
            "cancelling retired reset schedules failed ({})",
            failed.join("; ")
        );
        Ok(cancelled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn another_owners_rows_never_fill_or_reveal_the_limit() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let mine = "account-11111111-1111-4111-8111-111111111111".to_owned();
        let theirs = "account-22222222-2222-4222-8222-222222222222";
        let append = |lane: &'static str, at: i64| {
            let store = store.clone();
            async move {
                store
                    .append_provider_action_log(
                        lane,
                        "manual",
                        "succeeded",
                        "p",
                        "m",
                        None,
                        None,
                        at,
                    )
                    .await
                    .unwrap();
            }
        };
        append("anthropic", 1).await;
        store
            .append_provider_action_log(&mine, "manual", "succeeded", "p", "m", None, None, 2)
            .await
            .unwrap();
        for at in 3..10 {
            append(theirs, at).await;
        }
        let visible = store
            .visible_provider_action_logs(2, std::slice::from_ref(&mine))
            .await
            .unwrap();
        let lanes: Vec<_> = visible.iter().map(|log| log.provider.as_str()).collect();
        assert_eq!(lanes, [mine.as_str(), "anthropic"]);
        let stranger = store.visible_provider_action_logs(10, &[]).await.unwrap();
        assert_eq!(stranger.len(), 1);
        assert_eq!(stranger[0].provider, "anthropic");
    }

    /// The files that may name the tables of scheduled resets and their log. A move
    /// of these rows has to change each of them.
    const ALLOWED: [&str; 7] = [
        // The diagnostic views of PostgreSQL.
        "components/store/src/store.rs",
        "components/store/src/store/account_reset_schedules.rs",
        // The copy from PostgreSQL to SQLite.
        "components/store/src/store/copy.rs",
        "components/store/src/store/quota_admission/rows.rs",
        "components/store/src/store/reset_actions.rs",
        "components/store/src/store/restored_resets.rs",
        // Tests of the migrations.
        "src/migration_policy.rs",
    ];

    #[test]
    fn only_these_files_name_the_reset_tables() {
        let tables = [
            "provider_account_reset_schedules",
            "scheduled_provider_actions",
            "provider_action_logs",
        ];
        assert_eq!(
            crate::store::test_table_files::files_naming(&tables),
            ALLOWED
        );
    }
}
