//! The only place that reads, locks and writes `provider_account_registries`.
//!
//! Each call is one statement on the caller's own transaction. A second connection
//! could deadlock on `SQLite`. The lock of an owner's registry is the first lock that a
//! change of an account takes, before Machines, sessions, holds and Agents.
use super::super::{StorageBackend, Store};
use super::Registry;
use crate::store::observed_sql as sql;
use anyhow::Result;
use sqlx::Error;
use std::future::Future;

/// The registry of one owner as it is stored.
#[derive(Clone, Debug, PartialEq, Eq, sqlx::FromRow)]
pub(in crate::store) struct RegistryRow {
    pub(in crate::store) revision: i64,
    pub(in crate::store) value: String,
}

impl RegistryRow {
    pub(in crate::store) fn registry(&self) -> serde_json::Result<Registry> {
        serde_json::from_str(&self.value)
    }

    /// For a caller that cannot go on without it.
    pub(in crate::store) fn found(row: Option<Self>) -> Result<Self, Error> {
        row.ok_or(Error::RowNotFound)
    }
}

/// On a connection or a transaction of either database.
pub(in crate::store) trait RegistryRows {
    /// Lock the registry until the transaction ends. False if the owner has none; then
    /// nothing is locked.
    #[track_caller]
    fn lock_registry(&mut self, owner: &str) -> impl Future<Output = Result<bool, Error>> + Send;

    /// The same, but only if it still has this revision. The locked registry.
    #[track_caller]
    fn lock_registry_at(
        &mut self,
        owner: &str,
        revision: i64,
    ) -> impl Future<Output = Result<Option<RegistryRow>, Error>> + Send;

    /// Read it without a lock, or after [`RegistryRows::lock_registry`].
    #[track_caller]
    fn registry_row(
        &mut self,
        owner: &str,
    ) -> impl Future<Output = Result<Option<RegistryRow>, Error>> + Send;

    /// Read and lock it in one statement. `SQLite` has no lock of a row, so its caller
    /// has begun with `BEGIN IMMEDIATE`.
    #[track_caller]
    fn registry_row_for_change(
        &mut self,
        owner: &str,
    ) -> impl Future<Output = Result<Option<RegistryRow>, Error>> + Send;

    /// Write a registry that the caller has locked.
    #[track_caller]
    fn save_registry(
        &mut self,
        owner: &str,
        registry: &Registry,
    ) -> impl Future<Output = Result<()>> + Send;

    /// Lock the registry like [`RegistryRows::lock_registry`]. An owner without one gets
    /// an empty one, of revision 0.
    #[track_caller]
    fn open_registry(&mut self, owner: &str) -> impl Future<Output = Result<()>> + Send;

    /// The first registry of an owner. An error if there is one already.
    #[track_caller]
    fn create_registry(
        &mut self,
        owner: &str,
        registry: &Registry,
    ) -> impl Future<Output = Result<()>> + Send;
}

macro_rules! rows {
    ($connection:ty, $for_update:literal) => {
        impl RegistryRows for $connection {
            #[track_caller]
            fn lock_registry(
                &mut self,
                owner: &str,
            ) -> impl Future<Output = Result<bool, Error>> + Send {
                let lock = sql::query(
                    "UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1",
                )
                .bind(owner.to_owned());
                async move { Ok(lock.execute(self).await?.rows_affected() == 1) }
            }

            #[track_caller]
            fn lock_registry_at(
                &mut self,
                owner: &str,
                revision: i64,
            ) -> impl Future<Output = Result<Option<RegistryRow>, Error>> + Send {
                let lock = sql::query_as(
                    "UPDATE provider_account_registries SET revision=revision \
                     WHERE owner_user_id=$1 AND revision=$2 RETURNING revision,value",
                )
                .bind(owner.to_owned())
                .bind(revision);
                async move { lock.fetch_optional(self).await }
            }

            #[track_caller]
            fn registry_row(
                &mut self,
                owner: &str,
            ) -> impl Future<Output = Result<Option<RegistryRow>, Error>> + Send {
                let read = sql::query_as(
                    "SELECT revision,value FROM provider_account_registries WHERE owner_user_id=$1",
                )
                .bind(owner.to_owned());
                async move { read.fetch_optional(self).await }
            }

            #[track_caller]
            fn registry_row_for_change(
                &mut self,
                owner: &str,
            ) -> impl Future<Output = Result<Option<RegistryRow>, Error>> + Send {
                let read = sql::query_as(concat!(
                    "SELECT revision,value FROM provider_account_registries WHERE owner_user_id=$1",
                    $for_update
                ))
                .bind(owner.to_owned());
                async move { read.fetch_optional(self).await }
            }

            #[track_caller]
            fn save_registry(
                &mut self,
                owner: &str,
                registry: &Registry,
            ) -> impl Future<Output = Result<()>> + Send {
                let save = sql::query(
                    "UPDATE provider_account_registries SET revision=$1,value=$2 WHERE owner_user_id=$3",
                )
                .bind(registry.revision);
                let (value, owner) = (serde_json::to_string(registry), owner.to_owned());
                async move {
                    save.bind(value?).bind(owner).execute(self).await?;
                    Ok(())
                }
            }

            #[track_caller]
            fn open_registry(&mut self, owner: &str) -> impl Future<Output = Result<()>> + Send {
                let open = sql::query(
                    "INSERT INTO provider_account_registries (owner_user_id,revision,value) \
                     VALUES ($1,0,$2) ON CONFLICT (owner_user_id) DO UPDATE \
                     SET revision=provider_account_registries.revision",
                )
                .bind(owner.to_owned());
                let value = serde_json::to_string(&Registry::default());
                async move {
                    open.bind(value?).execute(self).await?;
                    Ok(())
                }
            }

            #[track_caller]
            fn create_registry(
                &mut self,
                owner: &str,
                registry: &Registry,
            ) -> impl Future<Output = Result<()>> + Send {
                let create = sql::query(
                    "INSERT INTO provider_account_registries(owner_user_id,revision,value) \
                     VALUES($1,$2,$3)",
                )
                .bind(owner.to_owned())
                .bind(registry.revision);
                let value = serde_json::to_string(registry);
                async move {
                    create.bind(value?).execute(self).await?;
                    Ok(())
                }
            }
        }
    };
}

rows!(sqlx::PgConnection, " FOR UPDATE");
rows!(sqlx::SqliteConnection, "");

macro_rules! read_all {
    ($store:expr, $query:expr) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => sql::query_as($query).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as($query).fetch_all(&db.pool).await?,
        }
    };
}

impl Store {
    /// Outside of a transaction.
    pub(in crate::store) async fn account_registry(
        &self,
        owner: &str,
    ) -> Result<Option<RegistryRow>> {
        let read = "SELECT revision,value FROM provider_account_registries WHERE owner_user_id=$1";
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as(read)
                    .bind(owner)
                    .fetch_optional(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as(read)
                    .bind(owner)
                    .fetch_optional(&db.pool)
                    .await?
            }
        })
    }

    /// Every owner who has a registry.
    pub(in crate::store) async fn registry_owners(&self) -> Result<Vec<String>> {
        let rows: Vec<(String,)> = read_all!(
            self,
            "SELECT owner_user_id FROM provider_account_registries ORDER BY owner_user_id"
        );
        Ok(rows.into_iter().map(|(owner,)| owner).collect())
    }

    /// Every owner with the stored registry.
    pub(in crate::store) async fn stored_registries(&self) -> Result<Vec<(String, String)>> {
        Ok(read_all!(
            self,
            "SELECT owner_user_id,value FROM provider_account_registries ORDER BY owner_user_id"
        ))
    }
}

#[cfg(test)]
#[path = "registry_rows_tests.rs"]
mod tests;
