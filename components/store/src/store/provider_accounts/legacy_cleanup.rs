//! Remove what the retired legacy default cards left in the account tables
//! (`docs/legacy-card-retirement.md`): every `card:<card>` browser share
//! member and every card browser enablement.
//!
//! The Controller runs it at every start, after the credential admission
//! gate and its migrations, before anything is served (never a CLI that may
//! share the database with a Controller from before the retirement). It is
//! idempotent. That covers the first upgrade, a re-upgrade after a rollback
//! (the previous Controller may have added card members again; `SQLx` would not
//! rerun a recorded migration) and a store copy (migrated empty, imported,
//! then opened by a Controller). Each affected owner's share
//! revision and account registry revision (column and serialized value) move
//! in the same transaction, so a share reset or an account mutation captured
//! against the earlier membership fails its compare. Family bindings a card
//! left stay: they keep its family out of the profile until a confirmed reset.
use super::super::{StorageBackend, Store};
use super::Registry;
use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};

/// The rows `settle_retired_intake_registrations` settles (one retired
/// Provider bound as `$1`) when their transcript is empty too, shared with the read-only startup preflight so
/// both always agree.
macro_rules! rejected_intake_registration {
    ($deleted:literal, $empty_queue:literal) => {
        concat!(
            "provider=$1 AND provider_account_id='default' AND ",
            $deleted,
            " IS NULL AND status='starting' ",
            "AND origin='api' AND system=TRUE AND machine_id<>'local' ",
            "AND owner_user_id IS NULL AND execution_binding IS NULL ",
            "AND workspace_id IS NULL AND agent_session_id IS NULL ",
            "AND provider_version='' AND provider_generation_digest='' ",
            "AND provider_auth_generation IS NULL AND provider_behavior IS NULL ",
            "AND next_seq=0 AND ",
            $empty_queue,
            " AND NOT EXISTS (SELECT 1 FROM prompt_dispatches WHERE session_id=sessions.id) ",
        )
    };
}

macro_rules! retire_rows {
    ($db:expr) => {{
        let mut tx = sql::begin(&$db.pool).await?;
        let owners: Vec<String> = sql::query_scalar(
            "SELECT owner_user_id FROM provider_browser_share_members WHERE member LIKE 'card:%' \
             UNION SELECT owner_user_id FROM provider_legacy_browsers",
        )
        .fetch_all(&mut *tx)
        .await?;
        for owner in &owners {
            // The account writer's owner lock (`locked_replay`): a write to
            // the registry row first, so a concurrent mutation either
            // commits before this read or waits for this transaction.
            sqlite_observe::query_origin("provider_accounts::legacy_cleanup", sql::query("UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1")
                .bind(owner)
                .execute(&mut *tx)).await?;
            let value: Option<String> = sql::query_scalar(
                "SELECT value FROM provider_account_registries WHERE owner_user_id=$1",
            )
            .bind(owner)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(value) = value {
                let mut registry: Registry =
                    serde_json::from_str(&value).context("decoding an account registry")?;
                registry.revision = registry
                    .revision
                    .checked_add(1)
                    .context("account registry revision exhausted")?;
                sql::query(
                    "UPDATE provider_account_registries SET revision=$1,value=$2 WHERE owner_user_id=$3",
                )
                .bind(registry.revision)
                .bind(serde_json::to_string(&registry)?)
                .bind(owner)
                .execute(&mut *tx)
                .await?;
            }
            sql::query(
                "UPDATE provider_browser_shares SET revision=revision+1 WHERE owner_user_id=$1 \
                 AND share_id IN (SELECT share_id FROM provider_browser_share_members \
                 WHERE owner_user_id=$1 AND member LIKE 'card:%')",
            )
            .bind(owner)
            .execute(&mut *tx)
            .await?;
            sql::query(
                "DELETE FROM provider_browser_share_members WHERE owner_user_id=$1 AND member LIKE 'card:%'",
            )
            .bind(owner)
            .execute(&mut *tx)
            .await?;
            // The table stays, empty, for a rolled-back Controller.
            sql::query("DELETE FROM provider_legacy_browsers WHERE owner_user_id=$1")
                .bind(owner)
                .execute(&mut *tx)
                .await?;
        }
        sql::commit(tx).await?;
        owners.len()
    }};
}

impl Store {
    /// Remove the retired cards' share members and browser enablements;
    /// returns the number of owners it changed.
    pub async fn retire_legacy_card_rows(&self) -> Result<usize> {
        let owners = match &self.backend {
            StorageBackend::Postgres(db) => retire_rows!(db),
            StorageBackend::Sqlite(db) => retire_rows!(db),
        };
        if owners > 0 {
            tracing::info!(
                owners,
                "removed retired legacy card share members and browsers"
            );
        }
        Ok(owners)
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

    /// The enrolled, non-revoked Machines a Service credential is delivered
    /// to, each with its enrollment identity (its encryption key's digest): a
    /// placeholder row without enrollment keys is no recipient.
    pub async fn credential_recipients(&self) -> Result<Vec<(String, String)>> {
        let mut recipients = Vec::new();
        for machine in self.list_machines().await? {
            if machine.revoked || machine.fingerprint.is_none() {
                continue;
            }
            if let Some(key) = self.machine_encryption_public_key(&machine.id).await? {
                recipients.push((machine.id, crate::digest::hex_sha256(key.as_bytes())));
            }
        }
        Ok(recipients)
    }

    /// Settle rows registered by the old enrolled-Machine intake path before
    /// the launch gate rejected the retired account. Only use this after the
    /// same dataset and root wipes have already passed retirement admission.
    pub async fn settle_retired_intake_registrations(&self) -> Result<Vec<String>> {
        let live = self.live_retired_default_sessions_settleable().await?;
        let empty = live.into_iter().filter(|(_, settleable)| *settleable);
        let empty: Vec<String> = empty.map(|(id, _)| id).collect();
        macro_rules! settle {
            ($db:expr, $updated:literal, $deleted:literal, $empty_queue:literal) => {{
                let mut tx = sql::begin(&$db.pool).await?;
                let mut settled = Vec::new();
                for provider in super::legacy_cards::retired_providers() {
                    for id in &empty {
                        // A session that has begun since then fails `next_seq`.
                        let ids = sql::query_scalar::<_, String>(concat!(
                            "UPDATE sessions SET status='crashed', ",
                            $updated,
                            " WHERE id=$2 AND ",
                            rejected_intake_registration!($deleted, $empty_queue),
                            "RETURNING id",
                        ))
                        .bind(provider)
                        .bind(id)
                        .fetch_all(&mut *tx)
                        .await?;
                        settled.extend(ids);
                    }
                }
                sql::commit(tx).await?;
                settled
            }};
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => {
                settle!(db, "updated_at=now()", "deleted_at", "queue='[]'::jsonb")
            }
            StorageBackend::Sqlite(db) => settle!(
                db,
                "updated_at_ms=CAST(strftime('%s','now') AS INTEGER)*1000",
                "deleted_at_ms",
                "json(queue)='[]'"
            ),
        })
    }

    /// Read-only: every live retired-default session with whether
    /// `settle_retired_intake_registrations` would settle it, which it would not
    /// when it cannot read the transcript. The startup admission
    /// preflight runs it beside the serving Controller.
    pub async fn live_retired_default_sessions_settleable(&self) -> Result<Vec<(String, bool)>> {
        macro_rules! classify {
            ($db:expr, $deleted:literal, $empty_queue:literal) => {{
                let mut rows = Vec::new();
                for provider in super::legacy_cards::retired_providers() {
                    rows.extend(
                        sql::query_as::<_, (String, bool)>(concat!(
                            "SELECT id, CASE WHEN ",
                            rejected_intake_registration!($deleted, $empty_queue),
                            " THEN TRUE ELSE FALSE END FROM sessions WHERE provider=$1 AND ",
                            $deleted,
                            " IS NULL AND provider_account_id='default' ",
                            "AND status IN ('starting','running','busy')",
                        ))
                        .bind(provider)
                        .fetch_all(&$db.pool)
                        .await?,
                    );
                }
                rows.sort();
                rows
            }};
        }
        let mut sessions = match &self.backend {
            StorageBackend::Postgres(db) => classify!(db, "deleted_at", "queue='[]'::jsonb"),
            StorageBackend::Sqlite(db) => classify!(db, "deleted_at_ms", "json(queue)='[]'"),
        };
        for (id, settleable) in &mut sessions {
            if *settleable {
                *settleable = self.transcript_is_empty(id).await;
            }
        }
        Ok(sessions)
    }

    async fn transcript_is_empty(&self, session: &str) -> bool {
        let count = async {
            let mut rows = self.transcript(session).await?;
            anyhow::Ok(rows.bounds(0..u64::MAX).await?.count)
        };
        match count.await {
            Ok(count) => count == 0,
            Err(error) => {
                tracing::warn!(session, error = %format_args!("{error:#}"),
                    "a retired registration stays: its transcript cannot be read");
                false
            }
        }
    }

    /// Live sessions (starting, running or busy) on a retired card's
    /// `default` account: their workers may still hold a card credential.
    pub async fn live_retired_default_sessions(&self) -> Result<Vec<String>> {
        let providers = super::legacy_cards::retired_providers();
        macro_rules! read {
            ($db:expr, $deleted:literal) => {
                sql::query_as::<_, (String, String)>(concat!(
                    "SELECT id, provider FROM sessions WHERE ",
                    $deleted,
                    " IS NULL AND provider_account_id='default' \
                     AND status IN ('starting','running','busy') ORDER BY id"
                ))
                .fetch_all(&$db.pool)
                .await?
            };
        }
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => read!(db, "deleted_at"),
            StorageBackend::Sqlite(db) => read!(db, "deleted_at_ms"),
        };
        Ok(rows
            .into_iter()
            .filter(|(_, provider)| providers.contains(&provider.as_str()))
            .map(|(id, _)| id)
            .collect())
    }
}
