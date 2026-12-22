//! Tables of the retired CI queue and change registry. Fleet replaced both.
//! Nothing reads or writes them; they stay, with their rows, until the legacy
//! tables are dropped together.
use super::{StorageBackend, Store};

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS registry_changes (
        id TEXT PRIMARY KEY NOT NULL, repo TEXT NOT NULL, branch TEXT NOT NULL, body TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS registry_revisions (
        id TEXT NOT NULL, revision INTEGER NOT NULL, body TEXT NOT NULL, PRIMARY KEY(id, revision));
    CREATE TABLE IF NOT EXISTS registry_bundles (
        id TEXT PRIMARY KEY NOT NULL, repo TEXT NOT NULL, branch TEXT NOT NULL, body TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS registry_candidates (
        repo TEXT NOT NULL, oid TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(repo, oid));
    CREATE TABLE IF NOT EXISTS registry_releases (
        id TEXT PRIMARY KEY NOT NULL, body TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS ci_hosts (
        host TEXT PRIMARY KEY NOT NULL, policy TEXT NOT NULL,
        runtime_only INTEGER NOT NULL, jobs INTEGER NOT NULL, cores INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS ci_workers (
        id TEXT PRIMARY KEY NOT NULL, host TEXT NOT NULL, registration TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS ci_jobs (
        id TEXT PRIMARY KEY NOT NULL, body TEXT NOT NULL, retries INTEGER NOT NULL DEFAULT 0);
    CREATE INDEX IF NOT EXISTS ci_ready ON ci_jobs(
        json_extract(body,'$.state'), json_extract(body,'$.priority') DESC);
    CREATE INDEX IF NOT EXISTS ci_parent ON ci_jobs(
        json_extract(body,'$.speculation_parent_job_id'));
";

impl Store {
    /// SQLite only, as before: `PostgreSQL` never had these tables.
    pub(super) async fn keep_retired_ci_tables(&self) -> anyhow::Result<()> {
        if let StorageBackend::Sqlite(db) = &self.backend {
            sqlx::raw_sql(SCHEMA).execute(&db.pool).await?;
        }
        Ok(())
    }
}
