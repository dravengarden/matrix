//! Automation Push v2 notification intents, enrollment-generation-bound
//! deliveries, single-query eligibility + key fetch, and atomic capability/prefs.

use crate::store::observed_sql as sql;
use anyhow::{Result, ensure};

use super::super::types::{
    AutomationNotificationDeliveryRecord, AutomationNotificationIntentRecord,
    EligiblePushDeliveryTarget,
};
use crate::store::{PostgresStorage, SqliteStorage};

#[derive(sqlx::FromRow)]
struct IntentRow {
    dedupe_key: String,
    owner_user_id: String,
    automation_id: String,
    run_id: String,
    category: String,
    headline: String,
    due_at_ms: i64,
    expires_at_ms: i64,
    state: String,
    created_at_ms: i64,
}

#[derive(sqlx::FromRow)]
struct DeliveryRow {
    dedupe_key: String,
    owner_user_id: String,
    automation_id: String,
    run_id: String,
    category: String,
    headline: String,
    expires_at_ms: i64,
    endpoint_sha256: String,
    subscription_generation: i64,
    attempts: i64,
}

#[derive(sqlx::FromRow)]
struct EligibleTargetRow {
    endpoint: String,
    p256dh: String,
    auth: String,
    subscription_generation: i64,
}

macro_rules! automation_notifications_impl {
    ($storage:ty, $db:ty, $begin:literal, $for_update:literal) => {
        impl $storage {
            pub(in crate::store::automations) async fn due_automation_notification_intents(
                &self,
                now_ms: i64,
                limit: i64,
            ) -> Result<Vec<AutomationNotificationIntentRecord>> {
                let rows = sql::query_as::<_, IntentRow>(
                    "SELECT dedupe_key, owner_user_id, automation_id, run_id, category, \
                            headline, due_at_ms, expires_at_ms, state, created_at_ms \
                     FROM automation_notification_intents \
                     WHERE state = 'pending' AND due_at_ms <= $1 \
                     ORDER BY due_at_ms ASC LIMIT $2",
                )
                .bind(now_ms)
                .bind(limit.clamp(1, 200))
                .fetch_all(&self.pool)
                .await?;
                Ok(rows
                    .into_iter()
                    .map(|r| AutomationNotificationIntentRecord {
                        dedupe_key: r.dedupe_key,
                        owner_user_id: r.owner_user_id,
                        automation_id: r.automation_id,
                        run_id: r.run_id,
                        category: r.category,
                        headline: r.headline,
                        due_at_ms: r.due_at_ms,
                        expires_at_ms: r.expires_at_ms,
                        state: r.state,
                        created_at_ms: r.created_at_ms,
                    })
                    .collect())
            }

            pub(in crate::store::automations) async fn expand_automation_notification_intent(
                &self,
                dedupe_key: &str,
                now_ms: i64,
            ) -> Result<usize> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::expand_automation_notification_intent").await?;
                let intent_sql = format!(
                    "SELECT dedupe_key, owner_user_id, automation_id, run_id, category, \
                            headline, due_at_ms, expires_at_ms, state, created_at_ms \
                     FROM automation_notification_intents \
                     WHERE dedupe_key = $1 AND state = 'pending'{}",
                    $for_update
                );
                let Some(intent) = sql::query_as::<_, IntentRow>(&intent_sql)
                    .bind(dedupe_key)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(0);
                };
                if intent.expires_at_ms <= now_ms {
                    sql::query(
                        "UPDATE automation_notification_intents SET state = 'expired' \
                         WHERE dedupe_key = $1",
                    )
                    .bind(dedupe_key)
                    .execute(&mut *tx)
                    .await?;
                    sql::commit(tx).await?;
                    return Ok(0);
                }

                // Bind delivery to the authoritative enrollment `s.subscription_generation`
                // and require matching capability advertisement on that exact enrollment.
                let targets: Vec<(String, i64)> = sql::query_as(
                    "SELECT s.endpoint_sha256, s.subscription_generation \
                     FROM web_push_subscriptions s \
                     JOIN web_push_subscription_capabilities c \
                       ON c.endpoint_sha256 = s.endpoint_sha256 \
                      AND c.owner_user_id = s.owner_user_id \
                      AND c.subscription_generation = s.subscription_generation \
                     LEFT JOIN automation_notification_prefs p \
                       ON p.endpoint_sha256 = s.endpoint_sha256 \
                      AND p.owner_user_id = s.owner_user_id \
                     WHERE s.owner_user_id = $1 \
                       AND c.max_payload_version >= 2 \
                       AND ( \
                           ($2 = 'completed' AND COALESCE(p.completed, TRUE)) \
                           OR ($2 = 'needs_attention' AND COALESCE(p.needs_attention, TRUE)) \
                           OR ($2 = 'failed' AND COALESCE(p.failed, TRUE)) \
                       )",
                )
                .bind(&intent.owner_user_id)
                .bind(&intent.category)
                .fetch_all(&mut *tx)
                .await?;

                let mut inserted = 0usize;
                for (endpoint_sha256, generation) in targets {
                    let res = sql::query(
                        "INSERT INTO automation_notification_deliveries ( \
                            dedupe_key, endpoint_sha256, subscription_generation, \
                            state, attempts, next_attempt_at_ms \
                         ) VALUES ($1, $2, $3, 'pending', 0, $4) \
                         ON CONFLICT (dedupe_key, endpoint_sha256) DO NOTHING",
                    )
                    .bind(dedupe_key)
                    .bind(&endpoint_sha256)
                    .bind(generation)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                    if res.rows_affected() > 0 {
                        inserted += 1;
                    }
                }
                sql::query(
                    "UPDATE automation_notification_intents SET state = 'expanded' \
                     WHERE dedupe_key = $1",
                )
                .bind(dedupe_key)
                .execute(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                Ok(inserted)
            }

            pub(in crate::store::automations) async fn due_automation_notification_deliveries(
                &self,
                now_ms: i64,
                limit: i64,
            ) -> Result<Vec<AutomationNotificationDeliveryRecord>> {
                let rows = sql::query_as::<_, DeliveryRow>(
                    "SELECT d.dedupe_key, i.owner_user_id, i.automation_id, i.run_id, \
                            i.category, i.headline, i.expires_at_ms, d.endpoint_sha256, \
                            d.subscription_generation, d.attempts \
                     FROM automation_notification_deliveries d \
                     JOIN automation_notification_intents i ON i.dedupe_key = d.dedupe_key \
                     WHERE d.state = 'pending' AND d.next_attempt_at_ms <= $1 \
                     ORDER BY d.next_attempt_at_ms ASC LIMIT $2",
                )
                .bind(now_ms)
                .bind(limit.clamp(1, 200))
                .fetch_all(&self.pool)
                .await?;
                Ok(rows
                    .into_iter()
                    .map(|r| AutomationNotificationDeliveryRecord {
                        dedupe_key: r.dedupe_key,
                        owner_user_id: r.owner_user_id,
                        automation_id: r.automation_id,
                        run_id: r.run_id,
                        category: r.category,
                        headline: r.headline,
                        expires_at_ms: r.expires_at_ms,
                        endpoint_sha256: r.endpoint_sha256,
                        subscription_generation: r.subscription_generation,
                        attempts: r.attempts,
                    })
                    .collect())
            }

            /// Single atomic joined eligibility check + subscription key fetch:
            /// verifies unseen run, unexpired intent, exact owner match, exact
            /// enrollment `subscription_generation` match, v2 capability on that
            /// generation, and category preference — all from one consistent snapshot.
            pub(in crate::store::automations) async fn fetch_eligible_automation_delivery_target(
                &self,
                dedupe_key: &str,
                run_id: &str,
                endpoint_sha256: &str,
                expected_generation: i64,
                category: &str,
                now_ms: i64,
            ) -> Result<Option<EligiblePushDeliveryTarget>> {
                let row = sql::query_as::<_, EligibleTargetRow>(
                    "SELECT s.endpoint, s.p256dh, s.auth, s.subscription_generation \
                     FROM automation_notification_intents i \
                     JOIN automation_runs r ON r.id = i.run_id \
                     JOIN web_push_subscriptions s \
                       ON s.endpoint_sha256 = $3 \
                      AND s.owner_user_id = r.owner_user_id \
                      AND s.owner_user_id = i.owner_user_id \
                      AND s.subscription_generation = $4 \
                     JOIN web_push_subscription_capabilities c \
                       ON c.endpoint_sha256 = s.endpoint_sha256 \
                      AND c.owner_user_id = s.owner_user_id \
                      AND c.subscription_generation = s.subscription_generation \
                     LEFT JOIN automation_notification_prefs p \
                       ON p.endpoint_sha256 = s.endpoint_sha256 \
                      AND p.owner_user_id = s.owner_user_id \
                     WHERE i.dedupe_key = $1 \
                       AND i.run_id = $2 \
                       AND i.state IN ('pending', 'expanded') \
                       AND i.expires_at_ms > $6 \
                       AND r.seen_at_ms IS NULL \
                       AND c.max_payload_version >= 2 \
                       AND ( \
                           ($5 = 'completed' AND COALESCE(p.completed, TRUE)) \
                           OR ($5 = 'needs_attention' AND COALESCE(p.needs_attention, TRUE)) \
                           OR ($5 = 'failed' AND COALESCE(p.failed, TRUE)) \
                       ) \
                     LIMIT 1",
                )
                .bind(dedupe_key)
                .bind(run_id)
                .bind(endpoint_sha256)
                .bind(expected_generation)
                .bind(category)
                .bind(now_ms)
                .fetch_optional(&self.pool)
                .await?;
                Ok(row.map(|r| EligiblePushDeliveryTarget {
                    endpoint: r.endpoint,
                    p256dh: r.p256dh,
                    auth: r.auth,
                    subscription_generation: r.subscription_generation,
                }))
            }

            pub(in crate::store::automations) async fn finish_automation_notification_delivery(
                &self,
                dedupe_key: &str,
                endpoint_sha256: &str,
                state: &str,
            ) -> Result<()> {
                sql::query(
                    "UPDATE automation_notification_deliveries SET state = $1 \
                     WHERE dedupe_key = $2 AND endpoint_sha256 = $3",
                )
                .bind(state)
                .bind(dedupe_key)
                .bind(endpoint_sha256)
                .execute(&self.pool)
                .await?;
                Ok(())
            }

            pub(in crate::store::automations) async fn retry_automation_notification_delivery(
                &self,
                dedupe_key: &str,
                endpoint_sha256: &str,
                attempts: i64,
                next_attempt_at_ms: i64,
            ) -> Result<()> {
                sql::query(
                    "UPDATE automation_notification_deliveries \
                     SET attempts = $1, next_attempt_at_ms = $2 \
                     WHERE dedupe_key = $3 AND endpoint_sha256 = $4",
                )
                .bind(attempts)
                .bind(next_attempt_at_ms)
                .bind(dedupe_key)
                .bind(endpoint_sha256)
                .execute(&self.pool)
                .await?;
                Ok(())
            }

            /// Atomically update browser-owned Push v2 capability (ONLY when explicitly
            /// advertised by the active service worker) and Automation category preferences
            /// bound to the locked `web_push_subscriptions.subscription_generation`.
            #[allow(clippy::too_many_arguments)]
            pub(in crate::store) async fn upsert_automation_push_settings(
                &self,
                endpoint_sha256: &str,
                owner_user_id: &str,
                advertised_max_payload_version: Option<i64>,
                completed: Option<bool>,
                needs_attention: Option<bool>,
                failed: Option<bool>,
                now_ms: i64,
                capture: bool,
                expected:Option<&crate::store::portolan::NotificationUpdate>,
            ) -> Result<i64> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::upsert_automation_push_settings").await?;
                let sub_sql = format!(
                    "SELECT subscription_generation FROM web_push_subscriptions \
                     WHERE endpoint_sha256 = $1 AND owner_user_id = $2{}",
                    $for_update
                );
                let generation: i64 = sql::query_scalar(&sub_sql)
                    .bind(endpoint_sha256)
                    .bind(owner_user_id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("subscription_not_found"))?;

                if let Some(version) = advertised_max_payload_version {
                    ensure!((1..=2).contains(&version), "unsupported_push_payload_version");
                    sql::query(
                        "INSERT INTO web_push_subscription_capabilities ( \
                            endpoint_sha256, owner_user_id, subscription_generation, \
                            max_payload_version, updated_at_ms \
                         ) VALUES ($1, $2, $3, $4, $5) \
                         ON CONFLICT (endpoint_sha256) DO UPDATE SET \
                            owner_user_id = EXCLUDED.owner_user_id, \
                            subscription_generation = EXCLUDED.subscription_generation, \
                            max_payload_version = EXCLUDED.max_payload_version, \
                            updated_at_ms = EXCLUDED.updated_at_ms",
                    )
                    .bind(endpoint_sha256)
                    .bind(owner_user_id)
                    .bind(generation)
                    .bind(version)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                }

                if let Some(edit)=expected {
                    let current:Option<i64>=sql::query_scalar("SELECT revision FROM automation_notification_prefs WHERE owner_user_id=$1 AND endpoint_sha256=$2 AND binding_id=$3")
                    .bind(owner_user_id).bind(endpoint_sha256).bind(&edit.binding).fetch_optional(&mut *tx).await?;
                    ensure!(generation==edit.generation && current==Some(edit.expected_revision),"notification_conflict");
                }
                let (binding,completed,attention,failed):(String,bool,bool,bool)=sql::query_as(
                    "INSERT INTO automation_notification_prefs (endpoint_sha256,owner_user_id,completed,needs_attention,failed,updated_at_ms,binding_id)
                     VALUES ($1,$2,COALESCE($3,FALSE),COALESCE($4,TRUE),COALESCE($5,TRUE),$6,$7)
                     ON CONFLICT (endpoint_sha256) DO UPDATE SET
                        owner_user_id=EXCLUDED.owner_user_id,
                        binding_id=CASE WHEN automation_notification_prefs.owner_user_id=$2 THEN COALESCE(automation_notification_prefs.binding_id,$7) ELSE $7 END,
                        revision=automation_notification_prefs.revision+1,
                        completed=COALESCE($3,automation_notification_prefs.completed),
                        needs_attention=COALESCE($4,automation_notification_prefs.needs_attention),
                        failed=COALESCE($5,automation_notification_prefs.failed),
                        updated_at_ms=EXCLUDED.updated_at_ms
                     RETURNING binding_id,completed,needs_attention,failed")
                .bind(endpoint_sha256).bind(owner_user_id).bind(completed).bind(needs_attention).bind(failed).bind(now_ms)
                .bind(crate::model::short_id::mint_l("notify")).fetch_one(&mut *tx).await?;
                if capture {
                    let projection=serde_json::to_string(&serde_json::json!({"kind":"notifications","id":binding,"version":1,
                      "fields":{"completed":completed,"needs_attention":attention,"failed":failed}}))?;
                    let op=crate::model::short_id::mint_l("push");
                    let digest=crate::digest::hex_sha256(projection.as_bytes());
                    self.append_portolan(&mut tx,crate::store::portolan::Edit{
                       owner:owner_user_id,operation:expected.map_or(&op,|e|&e.operation),
                       digest:expected.map_or(digest.as_str(),|e|e.digest.as_str()),agent_session:expected.and_then(|e|e.agent_session.as_deref()),
                       base:expected.map(|e|e.base),projection,privileged:false
                    }).await?;
                }
                sql::commit(tx).await?;
                Ok(generation)
            }
        }
    };
}

automation_notifications_impl!(PostgresStorage, sqlx::Postgres, "BEGIN", " FOR UPDATE");
automation_notifications_impl!(SqliteStorage, sqlx::Sqlite, "BEGIN IMMEDIATE", "");
