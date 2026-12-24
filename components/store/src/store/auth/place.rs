//! Which database the statements on the auth rows use: the main Store, or
//! `auth.sqlite3` once a start has found them there. If they are lost, every
//! statement is an error, never "no row". Only [`Store::locate_auth`] decides, and
//! nothing calls it yet.

use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

use super::file::{AuthFile, Lost, Place};
use crate::store::sqlite::SqliteStorage;
use crate::store::{ProductUser, StorageBackend, Store, observed_sql as sql};

enum At {
    File(StorageBackend),
    Lost(Lost),
}

/// Empty while the main Store has them. Set once, because they move only at a start.
#[derive(Default)]
pub(in crate::store) struct AuthPlace(OnceLock<At>);

/// Who is signed in cannot be told now. Never an answer about a credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthUnavailable(pub Lost);

impl std::fmt::Display for AuthUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the sign-ins are unavailable ({})", self.0.as_str())
    }
}

impl std::error::Error for AuthUnavailable {}

impl SqliteStorage {
    /// The file with the sign-ins, opened like the main Store. A file that is
    /// gone is an error and not created again.
    async fn open_auth(&self, path: &std::path::Path) -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(false)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(Duration::from_secs(15));
        let pool = SqlitePoolOptions::new()
            .max_connections(6)
            .acquire_timeout(Duration::from_secs(15))
            .connect_with(options)
            .await?;
        Ok(Self {
            runtime_policy: self.runtime_policy.clone(),
            pool,
            reservations: None,
            artifacts: self.artifacts.clone(),
            database_path: None,
            _observe_lifeline: None,
        })
    }
}

impl Store {
    /// Find out where the sign-ins are, once at a start, after the main Store was
    /// migrated and before a request is served. If this fails, they are lost until
    /// the next start.
    ///
    /// # Errors
    /// When it was asked before.
    pub async fn locate_auth(&self) -> Result<Place> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(Place::Main);
        };
        let Some(main) = db.database_path.clone() else {
            return Ok(Place::Main);
        };
        let origins = std::sync::Arc::clone(&self.origins);
        let look = tokio::task::spawn_blocking(move || {
            let file = AuthFile::beside(&main, &origins);
            (file.locate(), file.path().to_owned())
        });
        let (mut place, path) = match look.await {
            Ok((Ok(place), path)) => (place, path),
            Ok((Err(error), path)) => (unknown(&error), path),
            Err(error) => (unknown(&error.into()), std::path::PathBuf::new()),
        };
        let at = match &place {
            Place::Main => return Ok(place),
            Place::File { .. } => match db.open_auth(&path).await {
                Ok(file) => At::File(StorageBackend::Sqlite(file)),
                Err(error) => {
                    tracing::error!(error = %format!("{error:#}"), "the file with the sign-ins cannot be opened");
                    place = Place::Lost(Lost::Unreadable);
                    At::Lost(Lost::Unreadable)
                }
            },
            Place::Lost(lost) => At::Lost(*lost),
        };
        self.auth
            .0
            .set(at)
            .map_err(|_| anyhow!("the sign-ins were located before"))?;
        Ok(place)
    }

    /// The database with the auth rows.
    pub(in crate::store) fn auth_rows(&self) -> Result<&StorageBackend> {
        match self.auth.0.get() {
            None => Ok(&self.backend),
            Some(At::File(file)) => Ok(file),
            Some(At::Lost(lost)) => Err(AuthUnavailable(*lost).into()),
        }
    }

    /// The main Store and the file, if the rows are there.
    fn both(&self) -> Result<Option<(&SqliteStorage, &SqliteStorage)>> {
        match (self.auth_rows()?, &self.backend) {
            (StorageBackend::Sqlite(file), StorageBackend::Sqlite(main))
                if self.auth.0.get().is_some() =>
            {
                Ok(Some((main, file)))
            }
            _ => Ok(None),
        }
    }

    /// Add a user. The main Store keeps a row with ID and name, because sessions
    /// refer to it. It comes first: a crash then leaves a name that cannot sign
    /// in, and the next user of that name takes it over.
    pub(super) async fn add_user(&self, user: &ProductUser) -> Result<()> {
        let Some((main, file)) = self.both()? else {
            return dispatch_auth!(self, insert_user(user));
        };
        if file.user_by_id(&user.id).await?.is_none()
            && file.user_by_username(&user.username).await?.is_none()
        {
            main.forget_user_named(&user.username).await?;
            // Nobody signs in with this row.
            main.insert_user(&ProductUser {
                password_algo: "moved".into(),
                password_hash: "moved".into(),
                ..user.clone()
            })
            .await?;
        }
        #[cfg(test)]
        crate::store::preferences::faults::hit("before the user can sign in")?;
        file.insert_user(user).await
    }

    /// Delete a user: first what he signs in with, then his name.
    pub(in crate::store) async fn remove_user(&self, id: &str) -> Result<()> {
        let Some((main, file)) = self.both()? else {
            return dispatch_auth!(self, delete_user(id));
        };
        file.delete_user(id).await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("before the name of the user goes")?;
        main.delete_user(id).await
    }

    /// The rest of a deletion that a crash interrupted: `id` is no user any more.
    pub(in crate::store) async fn forget_name(&self, id: &str) -> Result<()> {
        match self.both()? {
            Some((main, _)) => main.delete_user(id).await,
            None => Ok(()),
        }
    }
}

impl SqliteStorage {
    async fn forget_user_named(&self, username: &str) -> Result<()> {
        sql::query("DELETE FROM users WHERE username = ?1")
            .bind(crate::store::normalized_product_username(username)?)
            .execute(&self.pool)
            .await
            .context("removing a name without a sign-in")?;
        Ok(())
    }
}

fn unknown(error: &anyhow::Error) -> Place {
    tracing::error!(error = %format!("{error:#}"), "cannot tell whether the sign-ins have moved");
    Place::Lost(Lost::UnknownMark)
}

#[cfg(test)]
#[path = "place_tests.rs"]
mod tests;

#[cfg(test)]
pub(in crate::store) async fn move_for_test(store: &Store, main: &std::path::Path) {
    tests::relocate(store, main).await;
    let place = store.locate_auth().await.unwrap();
    assert_eq!(place, Place::File { voided: None });
}
