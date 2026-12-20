//! Check the effective settings after `SQLx` applies connection options. SQLite
//! can return a different journal mode without failing the PRAGMA statement.

use super::sql;
use semver::Version;
use sqlx::{Connection as _, Error, SqliteConnection, sqlite::SqliteConnectOptions};

// SQLx retries after_connect errors until the pool times out. Check once
// outside the pool so startup reports the actual configuration mismatch.
pub(in crate::store) async fn preflight(options: &SqliteConnectOptions) -> Result<(), Error> {
    let mut conn = SqliteConnection::connect_with(options).await?;
    let verified = verify(&mut conn).await;
    verified.and(conn.close().await)
}

fn check(version: &str, journal: &str, synchronous: i64, foreign_keys: i64) -> Result<(), Error> {
    if Version::parse(version).is_ok_and(|v| v >= Version::new(3, 54, 1))
        && journal.eq_ignore_ascii_case("wal")
        && synchronous == 2
        && foreign_keys == 1
    {
        return Ok(());
    }
    Err(Error::Protocol(format!(
        "durable store requires SQLite >= 3.54.1, WAL, FULL (2), foreign keys ON (1); \
         got sqlite_version()={version}, journal_mode={journal}, synchronous={synchronous}, foreign_keys={foreign_keys}"
    )))
}

pub(in crate::store) async fn verify(conn: &mut SqliteConnection) -> Result<(), Error> {
    let (version, journal, synchronous, foreign_keys): (String, String, i64, i64) = sql::query_as(
        "SELECT sqlite_version(), journal_mode, synchronous, foreign_keys \
         FROM pragma_journal_mode, pragma_synchronous, pragma_foreign_keys",
    )
    .fetch_one(conn)
    .await?;
    check(&version, &journal, synchronous, foreign_keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durable_sqlite_requires_patched_version_and_each_pragma() {
        for version in ["3.54.1", "3.54.10", "3.100.0", "4.0.0"] {
            check(version, "wal", 2, 1).unwrap();
        }
        for version in ["3.9.9", "3.54.0", "3.54.1-rc.1", "unknown"] {
            assert!(check(version, "wal", 2, 1).is_err());
        }
        assert!(check("3.54.1", "delete", 2, 1).is_err());
        assert!(check("3.54.1", "wal", 1, 1).is_err());
        assert!(check("3.54.1", "wal", 2, 0).is_err());
    }

    #[tokio::test]
    async fn durable_sqlite_preflight_reports_mismatch_before_pool_timeout() {
        use sqlx::sqlite::{SqliteJournalMode, SqliteSynchronous};
        let root = tempfile::tempdir().unwrap();
        let options = SqliteConnectOptions::new()
            .filename(root.path().join("mismatch.db"))
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal);
        let error = tokio::time::timeout(std::time::Duration::from_secs(2), preflight(&options))
            .await
            .expect("preflight waited for a pool timeout")
            .unwrap_err();
        let Error::Protocol(message) = error else {
            panic!("expected a durability mismatch, got {error}");
        };
        assert!(message.contains("requires SQLite >= 3.54.1, WAL, FULL (2)"));
        assert!(message.contains("journal_mode=wal, synchronous=1, foreign_keys=1"));
    }

    #[tokio::test]
    async fn durable_sqlite_checks_each_writer_connection() {
        let root = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", root.path().join("store.db").display());
        let db = super::super::SqliteStorage::connect(&url, root.path().join("artifacts"))
            .await
            .unwrap();
        let mut first = db.pool.acquire().await.unwrap();
        let mut second = db.pool.acquire().await.unwrap();
        verify(&mut first).await.unwrap();
        verify(&mut second).await.unwrap();
        sql::query("PRAGMA synchronous = NORMAL")
            .execute(&mut *second)
            .await
            .unwrap();
        assert!(verify(&mut second).await.is_err());
        verify(&mut first).await.unwrap();
    }
}
