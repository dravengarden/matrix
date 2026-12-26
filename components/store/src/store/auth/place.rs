//! Which database the statements on the auth rows use: the main Store, or
//! `auth.sqlite3` once a start has found them there. If they are lost, every
//! statement is an error, never "no row". Only [`Store::locate_auth`] decides, at a
//! start.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

use super::file::{AuthFile, Lost, Place};
use crate::store::portolan::authorization::{Gate, keep_sign_ins};
use crate::store::sqlite::SqliteStorage;
use crate::store::{ProductUser, StorageBackend, Store, observed_sql as sql};

enum At {
    File(StorageBackend),
    Lost(Lost),
}

/// Empty while the main Store has them. Set once, because they move only at a start.
#[derive(Default)]
pub(in crate::store) struct AuthPlace {
    at: OnceLock<At>,
    /// The main Store was asked for them.
    asked: AtomicBool,
    /// Between a confirmation, which relies on a sign-in until its commit in the
    /// main Store, and whatever ends a sign-in in the file. One for all users.
    /// A request takes the write lock of the main Store, then this, then the
    /// file.
    gate: Gate,
}

impl AuthPlace {
    /// Where to ask for a sign-in that a request relies on, if not in the main
    /// Store. It stays as it is until that request ends.
    ///
    /// # Errors
    /// When the sign-ins are lost, or when one is ending and that takes too long.
    pub(in crate::store) async fn confirming(&self) -> Result<Option<&SqliteStorage>> {
        match self.at.get() {
            Some(At::File(StorageBackend::Sqlite(file))) => {
                keep_sign_ins(&self.gate).await?;
                Ok(Some(file))
            }
            Some(At::Lost(lost)) => Err(AuthUnavailable(*lost).into()),
            _ => {
                self.asked.store(true, Ordering::Release);
                Ok(None)
            }
        }
    }

    /// Whether no confirmation relies on a sign-in now.
    #[cfg(test)]
    pub(super) fn is_free(&self) -> bool {
        self.gate.try_write().is_ok()
    }
}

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
            #[cfg(any(test, feature = "test-support"))]
            seeded: false,
            database_path: None,
            _observe_lifeline: None,
            usage: std::sync::Arc::default(),
            auth: std::sync::Arc::default(),
        })
    }
}

impl Store {
    /// Find out where the sign-ins are, once at a start, after the main Store was
    /// migrated and before a request is served. If this fails, they are lost until
    /// the next start.
    ///
    /// # Errors
    /// When a restore could not end the sign-ins of the administrators, or when
    /// something asked before this and so got the rows left behind. The start must
    /// not go on then.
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
        let (place, path) = look.await?;
        let mut place = place?;
        ensure!(
            place == Place::Main || !db.auth.asked.load(Ordering::Acquire),
            "the sign-ins were read before the start knew where they are"
        );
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
        ensure!(
            db.auth.at.set(at).is_ok(),
            "the sign-ins were located before"
        );
        Ok(place)
    }

    /// The database with the auth rows.
    pub(in crate::store) fn auth_rows(&self) -> Result<&StorageBackend> {
        match self.moved_sign_ins() {
            None => {
                if let StorageBackend::Sqlite(db) = &self.backend {
                    db.auth.asked.store(true, Ordering::Release);
                }
                Ok(&self.backend)
            }
            Some(At::File(file)) => Ok(file),
            Some(At::Lost(lost)) => Err(AuthUnavailable(*lost).into()),
        }
    }

    fn moved_sign_ins(&self) -> Option<&At> {
        match &self.backend {
            StorageBackend::Sqlite(db) => db.auth.at.get(),
            StorageBackend::Postgres(_) => None,
        }
    }

    /// Only confirmations in the main Store start a read snapshot there.
    /// A separate sign-in file has its own gate, which may take time to enter.
    pub(in crate::store) fn confirmation_reads_main(&self) -> bool {
        self.moved_sign_ins().is_none()
    }

    /// Whether every request with a sign-in is refused until the next start.
    #[must_use]
    pub fn sign_ins_lost(&self) -> bool {
        matches!(self.moved_sign_ins(), Some(At::Lost(_)))
    }

    pub(super) fn sign_ins_moved(&self) -> bool {
        self.moved_sign_ins().is_some()
    }

    /// Before a sign-in ends in the file: wait for the confirmations that rely on
    /// one, however long it takes. In the main Store its write lock does this.
    pub(super) async fn ending_sign_ins(&self) -> Option<tokio::sync::RwLockWriteGuard<'_, ()>> {
        match &self.backend {
            StorageBackend::Sqlite(db) if db.auth.at.get().is_some() => {
                Some(db.auth.gate.write().await)
            }
            _ => None,
        }
    }

    /// The main Store and the file, if the rows are there.
    pub(in crate::store) fn both(&self) -> Result<Option<(&SqliteStorage, &SqliteStorage)>> {
        match (self.auth_rows()?, &self.backend) {
            (StorageBackend::Sqlite(file), StorageBackend::Sqlite(main))
                if self.moved_sign_ins().is_some() =>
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
        {
            let _ended = self.ending_sign_ins().await;
            file.delete_user(id).await?;
        }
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

#[cfg(test)]
#[path = "place_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
pub(in crate::store) async fn move_for_test(store: &Store, main: &std::path::Path) {
    tests::relocate(store, main).await;
    if let StorageBackend::Sqlite(db) = &store.backend {
        // The next start in the same process.
        db.auth.asked.store(false, Ordering::Release);
    }
    let place = store.locate_auth().await.unwrap();
    assert_eq!(place, Place::File { voided: None });
}
