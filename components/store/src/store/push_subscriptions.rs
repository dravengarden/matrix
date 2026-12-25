//! The browsers that get pushes. All SQL that writes these rows is here; the files
//! that read them with their own rows are named by the test in `store/auth.rs`.

use super::portolan::{Edit, NotificationUpdate, tombstone};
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

/// A change of what a browser subscribed to, in one transaction.
pub(super) enum PushChange<'a> {
    Subscribe {
        row: &'a StoredSubscription,
        session: Option<&'a str>,
        now_ms: i64,
    },
    /// With a generation, only that one.
    Unsubscribe {
        endpoint: &'a str,
        generation: Option<i64>,
    },
    SignOut {
        session: &'a str,
    },
    Settings(PushSettings<'a>),
}

#[derive(Clone, Copy)]
pub(super) struct PushSettings<'a> {
    pub endpoint: &'a str,
    pub owner: &'a str,
    pub max_payload_version: Option<i64>,
    pub completed: Option<bool>,
    pub needs_attention: Option<bool>,
    pub failed: Option<bool>,
    pub now_ms: i64,
    pub expected: Option<&'a NotificationUpdate>,
}

/// What such a change writes to the journal of the main Store. No key and no
/// address is in it.
pub(super) struct PushEdit {
    pub owner: String,
    pub operation: String,
    pub digest: String,
    pub agent_session: Option<String>,
    pub base: Option<i64>,
    pub projection: String,
}

impl PushEdit {
    pub(super) fn removed(owner: String, binding: &str) -> Self {
        let projection = tombstone("notifications", binding);
        Self {
            owner,
            operation: crate::model::short_id::mint_l("remove"),
            digest: crate::digest::hex_sha256(projection.as_bytes()),
            agent_session: None,
            base: None,
            projection,
        }
    }

    pub(super) fn entry(&self) -> Edit<'_> {
        Edit {
            owner: &self.owner,
            operation: &self.operation,
            digest: &self.digest,
            agent_session: self.agent_session.as_deref(),
            base: self.base,
            projection: self.projection.clone(),
            privileged: false,
        }
    }
}

impl Store {
    /// Enroll an endpoint for an account, taking it over from any other.
    pub async fn upsert_web_push_subscription(
        &self,
        subscription: &StoredSubscription,
        enrolled_session_id: Option<&str>,
        now_ms: i64,
    ) -> Result<()> {
        let guard = self.portolan.admit().await?;
        let change = PushChange::Subscribe {
            row: subscription,
            session: enrolled_session_id,
            now_ms,
        };
        self.change_push(&change, guard.enabled).await?;
        Ok(())
    }

    pub async fn remove_web_push_subscription(&self, endpoint_sha256: &str) -> Result<()> {
        let guard = self.portolan.admit().await?;
        let change = PushChange::Unsubscribe {
            endpoint: endpoint_sha256,
            generation: None,
        };
        self.change_push(&change, guard.enabled).await?;
        Ok(())
    }

    pub async fn remove_web_push_subscription_if_generation(
        &self,
        endpoint_sha256: &str,
        expected_generation: i64,
    ) -> Result<bool> {
        let guard = self.portolan.admit().await?;
        let change = PushChange::Unsubscribe {
            endpoint: endpoint_sha256,
            generation: Some(expected_generation),
        };
        Ok(self.change_push(&change, guard.enabled).await? > 0)
    }

    /// Logout: what the ended cookie session enrolled stops being delivered.
    pub async fn remove_web_push_subscriptions_of_session(&self, session_id: &str) -> Result<()> {
        let guard = self.portolan.admit().await?;
        let change = PushChange::SignOut {
            session: session_id,
        };
        self.change_push(&change, guard.enabled).await?;
        Ok(())
    }

    pub async fn web_push_subscriptions(&self, owner: &str) -> Result<Vec<StoredSubscription>> {
        dispatch_auth!(self, web_push_subscriptions(owner))
    }

    pub async fn web_push_subscription(
        &self,
        endpoint_sha256: &str,
    ) -> Result<Option<StoredSubscription>> {
        dispatch_auth!(self, web_push_subscription(endpoint_sha256))
    }
}

macro_rules! implementation {
    ($backend:ty, $db:ty, $begin:literal) => {
        impl $backend {
            /// Change the rows and the journal in one commit.
            pub(super) async fn change_push(
                &self,
                change: &PushChange<'_>,
                capture: bool,
            ) -> Result<i64> {
                let label = if matches!(change, PushChange::Settings(_)) {
                    "automations::upsert_automation_push_settings"
                } else {
                    "push_subscriptions::change_push"
                };
                // The journal reads the rows first, and SQLite does not let a
                // transaction wait for another writer after it has read.
                let mut tx = sql::labeled_begin(&self.pool, $begin, label).await?;
                let (answer, edits) = Self::apply_push(&mut tx, change, capture).await?;
                for edit in &edits {
                    self.append_portolan(&mut tx, edit.entry()).await?;
                }
                sql::commit(tx).await?;
                Ok(answer)
            }

            /// Change only the rows. The answer is the generation for settings,
            /// and otherwise how many subscriptions changed.
            pub(super) async fn apply_push(
                tx: &mut sqlx::Transaction<'_, $db>,
                change: &PushChange<'_>,
                capture: bool,
            ) -> Result<(i64, Vec<PushEdit>)> {
                let ends = match change {
                    PushChange::Settings(settings) => {
                        return Self::apply_push_settings(tx, settings, capture).await;
                    }
                    PushChange::Subscribe { row, .. } => (
                        (Some(row.endpoint_sha256.as_str()), None),
                        None,
                        Some(row.owner_user_id.as_str()),
                    ),
                    PushChange::Unsubscribe {
                        endpoint,
                        generation,
                    } => ((Some(*endpoint), *generation), None, None),
                    PushChange::SignOut { session } => ((None, None), Some(*session), None),
                };
                let edits = if capture {
                    Self::removed_push_edits(tx, ends.0, ends.1, ends.2).await?
                } else {
                    Vec::new()
                };
                let changed = match change {
                    PushChange::Subscribe {
                        row,
                        session,
                        now_ms,
                    } => Self::subscribe_push(tx, row, *session, *now_ms).await?,
                    PushChange::Unsubscribe {
                        endpoint,
                        generation: None,
                    } => sql::query("DELETE FROM web_push_subscriptions WHERE endpoint_sha256 = $1")
                        .bind(*endpoint)
                        .execute(&mut **tx)
                        .await
                        .context("DELETE Web Push subscription")?
                        .rows_affected(),
                    PushChange::Unsubscribe {
                        endpoint,
                        generation: Some(generation),
                    } => sql::query(
                        "DELETE FROM web_push_subscriptions \
                         WHERE endpoint_sha256 = $1 AND subscription_generation = $2",
                    )
                    .bind(*endpoint)
                    .bind(*generation)
                    .execute(&mut **tx)
                    .await
                    .context("DELETE Web Push subscription with generation guard")?
                    .rows_affected(),
                    PushChange::SignOut { session } => {
                        sql::query("DELETE FROM web_push_subscriptions WHERE enrolled_session_id = $1")
                            .bind(*session)
                            .execute(&mut **tx)
                            .await
                            .context("DELETE Web Push subscriptions of a session")?
                            .rows_affected()
                    }
                    PushChange::Settings(_) => unreachable!("applied above"),
                };
                Ok((i64::try_from(changed)?, edits))
            }

            async fn subscribe_push(
                tx: &mut sqlx::Transaction<'_, $db>,
                subscription: &StoredSubscription,
                enrolled_session_id: Option<&str>,
                now_ms: i64,
            ) -> Result<u64> {
                // Advance subscription_generation whenever owner or encryption keys change so
                // pending Automation Push v2 deliveries bound to a prior enrollment can never
                // encrypt to replacement keys or delete a replacement subscription on late 410.
                let done = sql::query(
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
                .execute(&mut **tx)
                .await
                .context("UPSERT Web Push subscription")?;
                Ok(done.rows_affected())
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

implementation!(PostgresStorage, sqlx::Postgres, "BEGIN");
implementation!(SqliteStorage, sqlx::Sqlite, "BEGIN IMMEDIATE");
