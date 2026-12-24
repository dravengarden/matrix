//! The browsers that get pushes. All SQL that writes these rows is here; the files
//! that read them with their own rows are named by the test in `store/auth.rs`.

use super::{PostgresStorage, SqliteStorage, StorageBackend, Store};
use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};

#[derive(Debug, Clone)]
pub struct StoredSubscription {
    pub endpoint_sha256: String,
    pub endpoint: String,
    pub owner_user_id: String,
    pub p256dh: String,
    pub auth: String,
    pub preferences: String,
}

type SubscriptionRow = (String, String, String, String, String, String);

fn subscription(row: SubscriptionRow) -> StoredSubscription {
    let (endpoint_sha256, endpoint, owner_user_id, p256dh, auth, preferences) = row;
    StoredSubscription {
        endpoint_sha256,
        endpoint,
        owner_user_id,
        p256dh,
        auth,
        preferences,
    }
}

const SUBSCRIPTION_COLUMNS: &str =
    "endpoint_sha256, endpoint, owner_user_id, p256dh, auth, preferences";

impl Store {
    /// Enroll an endpoint for an account, taking it over from any other.
    pub async fn upsert_web_push_subscription(
        &self,
        subscription: &StoredSubscription,
        enrolled_session_id: Option<&str>,
        now_ms: i64,
    ) -> Result<()> {
        let guard = self.portolan.admit().await?;
        dispatch_storage!(
            self,
            upsert_web_push_subscription(subscription, enrolled_session_id, now_ms, guard.enabled)
        )
    }

    pub async fn remove_web_push_subscription(&self, endpoint_sha256: &str) -> Result<()> {
        let guard = self.portolan.admit().await?;
        dispatch_storage!(
            self,
            remove_web_push_subscription(endpoint_sha256, guard.enabled)
        )
    }

    pub async fn remove_web_push_subscription_if_generation(
        &self,
        endpoint_sha256: &str,
        expected_generation: i64,
    ) -> Result<bool> {
        let guard = self.portolan.admit().await?;
        dispatch_storage!(
            self,
            remove_web_push_subscription_if_generation(
                endpoint_sha256,
                expected_generation,
                guard.enabled
            )
        )
    }

    /// Logout: what the ended cookie session enrolled stops being delivered.
    pub async fn remove_web_push_subscriptions_of_session(&self, session_id: &str) -> Result<()> {
        let guard = self.portolan.admit().await?;
        dispatch_storage!(
            self,
            remove_web_push_subscriptions_of_session(session_id, guard.enabled)
        )
    }

    pub async fn web_push_subscriptions(&self, owner: &str) -> Result<Vec<StoredSubscription>> {
        dispatch_storage!(self, web_push_subscriptions(owner))
    }

    pub async fn web_push_subscription(
        &self,
        endpoint_sha256: &str,
    ) -> Result<Option<StoredSubscription>> {
        dispatch_storage!(self, web_push_subscription(endpoint_sha256))
    }
}

macro_rules! implementation {
    ($backend:ty) => {
        impl $backend {
            async fn upsert_web_push_subscription(
                &self,
                subscription: &StoredSubscription,
                enrolled_session_id: Option<&str>,
                now_ms: i64,capture:bool,
            ) -> Result<()> {
                let mut tx=sql::begin(&self.pool).await?;
                self.capture_removed(&mut tx,capture,Some(&subscription.endpoint_sha256),None,None,Some(&subscription.owner_user_id)).await?;
                // Advance subscription_generation whenever owner or encryption keys change so
                // pending Automation Push v2 deliveries bound to a prior enrollment can never
                // encrypt to replacement keys or delete a replacement subscription on late 410.
                sql::query(
                    "INSERT INTO web_push_subscriptions(endpoint_sha256, endpoint, owner_user_id, \
                     enrolled_session_id, p256dh, auth, preferences, updated_at_ms, subscription_generation) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 1) \
                     ON CONFLICT(endpoint_sha256) DO UPDATE SET \
                     subscription_generation = CASE \
                       WHEN web_push_subscriptions.owner_user_id <> EXCLUDED.owner_user_id \
                         OR web_push_subscriptions.p256dh <> EXCLUDED.p256dh \
                         OR web_push_subscriptions.auth <> EXCLUDED.auth \
                       THEN web_push_subscriptions.subscription_generation + 1 \
                       ELSE web_push_subscriptions.subscription_generation \
                     END, \
                     owner_user_id = EXCLUDED.owner_user_id, \
                     enrolled_session_id = EXCLUDED.enrolled_session_id, p256dh = EXCLUDED.p256dh, \
                     auth = EXCLUDED.auth, preferences = EXCLUDED.preferences, \
                     updated_at_ms = EXCLUDED.updated_at_ms",
                )
                .bind(&subscription.endpoint_sha256)
                .bind(&subscription.endpoint)
                .bind(&subscription.owner_user_id)
                .bind(enrolled_session_id)
                .bind(&subscription.p256dh)
                .bind(&subscription.auth)
                .bind(&subscription.preferences)
                .bind(now_ms)
                .execute(&mut *tx)
                .await
                .context("UPSERT Web Push subscription")?;
                sql::commit(tx).await?;
                Ok(())
            }

            async fn remove_web_push_subscription(&self, endpoint_sha256: &str,capture:bool) -> Result<()> {
                let mut tx=sql::begin(&self.pool).await?;
                self.capture_removed(&mut tx,capture,Some(endpoint_sha256),None,None,None).await?;
                sql::query("DELETE FROM web_push_subscriptions WHERE endpoint_sha256 = $1")
                    .bind(endpoint_sha256)
                    .execute(&mut *tx)
                    .await
                    .context("DELETE Web Push subscription")?;
                sql::commit(tx).await?;
                Ok(())
            }

            async fn remove_web_push_subscription_if_generation(
                &self,
                endpoint_sha256: &str,
                expected_generation: i64,capture:bool,
            ) -> Result<bool> {
                let mut tx=sql::begin(&self.pool).await?;
                self.capture_removed(&mut tx,capture,Some(endpoint_sha256),Some(expected_generation),None,None).await?;
                let res = sql::query(
                    "DELETE FROM web_push_subscriptions \
                     WHERE endpoint_sha256 = $1 AND subscription_generation = $2",
                )
                .bind(endpoint_sha256)
                .bind(expected_generation)
                .execute(&mut *tx)
                .await
                .context("DELETE Web Push subscription with generation guard")?;
                sql::commit(tx).await?;
                Ok(res.rows_affected() > 0)
            }

            async fn remove_web_push_subscriptions_of_session(&self, session_id: &str,capture:bool) -> Result<()> {
                let mut tx=sql::begin(&self.pool).await?;
                self.capture_removed(&mut tx,capture,None,None,Some(session_id),None).await?;
                sql::query("DELETE FROM web_push_subscriptions WHERE enrolled_session_id = $1")
                    .bind(session_id)
                    .execute(&mut *tx)
                    .await
                    .context("DELETE Web Push subscriptions of a session")?;
                sql::commit(tx).await?;
                Ok(())
            }

            async fn web_push_subscriptions(&self, owner: &str) -> Result<Vec<StoredSubscription>> {
                let rows: Vec<SubscriptionRow> = sql::query_as(&format!(
                    "SELECT {SUBSCRIPTION_COLUMNS} FROM web_push_subscriptions WHERE owner_user_id = $1"
                ))
                .bind(owner)
                .fetch_all(&self.pool)
                .await
                .context("SELECT Web Push subscriptions")?;
                Ok(rows.into_iter().map(subscription).collect())
            }

            async fn web_push_subscription(
                &self,
                endpoint_sha256: &str,
            ) -> Result<Option<StoredSubscription>> {
                let row: Option<SubscriptionRow> = sql::query_as(&format!(
                    "SELECT {SUBSCRIPTION_COLUMNS} FROM web_push_subscriptions WHERE endpoint_sha256 = $1"
                ))
                .bind(endpoint_sha256)
                .fetch_optional(&self.pool)
                .await
                .context("SELECT Web Push subscription")?;
                Ok(row.map(subscription))
            }
        }
    };
}

implementation!(PostgresStorage);
implementation!(SqliteStorage);
