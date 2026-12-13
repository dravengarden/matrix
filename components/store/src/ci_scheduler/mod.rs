//! Pull scheduling for trusted worker registrations. The caller owns worker
//! authentication, telemetry collection and one train per repository lane.
use anyhow::Result;
use sqlx::SqlitePool;

pub mod queue;
pub mod train;
pub mod worker_pool;
pub use queue::*;
pub use train::*;
pub use worker_pool::*;

#[derive(Clone)]
pub struct CiSchedulerStore(SqlitePool);

impl CiSchedulerStore {
    pub async fn init_schema(pool: &SqlitePool) -> Result<Self> {
        sqlx::raw_sql("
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
        ").execute(pool).await?;
        Ok(Self(pool.clone()))
    }
}

#[cfg(test)]
mod tests;
