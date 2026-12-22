//! Where a browser wants to hear about runs. This stays with the browser's push
//! subscription, whose generation and keys it is read with.
use crate::store::observed_sql as sql;
use anyhow::{Result, ensure};

use super::types::EligiblePushDeliveryTarget;
use crate::store::{PostgresStorage, SqliteStorage};

#[derive(sqlx::FromRow)]
struct EligibleTargetRow {
    endpoint: String,
    p256dh: String,
    auth: String,
    subscription_generation: i64,
}

macro_rules! automation_push_impl {
    ($storage:ty, $db:ty, $begin:literal, $for_update:literal) => {
        impl $storage {
            pub(in crate::store::automations) async fn automation_push_targets(
                &self,
                owner: &str,
                category: &str,
            ) -> Result<Vec<(String, i64)>> {
                Ok(sql::query_as(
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
                       ) \
                     ORDER BY s.endpoint_sha256",
                )
                .bind(owner)
                .bind(category)
                .fetch_all(&self.pool)
                .await?)
            }

            /// The keys to push with, read together with every condition: the
            /// owner's exact enrollment, its payload version and its
            /// preference for this category.
            pub(in crate::store::automations) async fn fetch_eligible_automation_delivery_target(
                &self,
                owner: &str,
                endpoint_sha256: &str,
                expected_generation: i64,
                category: &str,
            ) -> Result<Option<EligiblePushDeliveryTarget>> {
                let row = sql::query_as::<_, EligibleTargetRow>(
                    "SELECT s.endpoint, s.p256dh, s.auth, s.subscription_generation \
                     FROM web_push_subscriptions s \
                     JOIN web_push_subscription_capabilities c \
                       ON c.endpoint_sha256 = s.endpoint_sha256 \
                      AND c.owner_user_id = s.owner_user_id \
                      AND c.subscription_generation = s.subscription_generation \
                     LEFT JOIN automation_notification_prefs p \
                       ON p.endpoint_sha256 = s.endpoint_sha256 \
                      AND p.owner_user_id = s.owner_user_id \
                     WHERE s.owner_user_id = $1 \
                       AND s.endpoint_sha256 = $3 \
                       AND s.subscription_generation = $4 \
                       AND c.max_payload_version >= 2 \
                       AND ( \
                           ($2 = 'completed' AND COALESCE(p.completed, TRUE)) \
                           OR ($2 = 'needs_attention' AND COALESCE(p.needs_attention, TRUE)) \
                           OR ($2 = 'failed' AND COALESCE(p.failed, TRUE)) \
                       ) \
                     LIMIT 1",
                )
                .bind(owner)
                .bind(category)
                .bind(endpoint_sha256)
                .bind(expected_generation)
                .fetch_optional(&self.pool)
                .await?;
                Ok(row.map(|r| EligiblePushDeliveryTarget {
                    endpoint: r.endpoint,
                    p256dh: r.p256dh,
                    auth: r.auth,
                    subscription_generation: r.subscription_generation,
                }))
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

automation_push_impl!(PostgresStorage, sqlx::Postgres, "BEGIN", " FOR UPDATE");
automation_push_impl!(SqliteStorage, sqlx::Sqlite, "BEGIN IMMEDIATE", "");
