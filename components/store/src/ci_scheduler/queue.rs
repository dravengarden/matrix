use super::{ArgusTelemetry, CiSchedulerStore, worker_pool::capacity};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, types::Json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    GateSlice,
    NixBuild,
    Bisect,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Weight {
    Light,
    Heavy,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Leased,
    Succeeded,
    Failed,
    CancelledSuperseded,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReasonCode {
    SourceUnavailable,
    MergeConflict,
    GateFailed,
    WorkerLost,
    InsufficientCapacity,
    LaneSuperseded,
    PolicyMismatch,
    RollbackIncompatible,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiJob {
    pub job_id: String,
    pub repo: String,
    pub candidate_oid: String,
    pub target_branch: String,
    pub kind: JobKind,
    pub required_arch: String,
    pub required_capabilities: Vec<String>,
    pub weight: Weight,
    pub priority: i32,
    pub speculation_parent_job_id: Option<String>,
    pub state: JobState,
    pub worker_id: Option<String>,
    pub lease_expires_at_ms: Option<i64>,
    pub reason_code: Option<ReasonCode>,
}

/// Workers must use --max-jobs 1 and --cores nix_cores and stop at expiry.
/// The attempt fences late replies even after reclaim by the same worker.
#[derive(Debug)]
pub struct Lease {
    job: CiJob,
    pub nix_cores: u32,
    attempt: u32,
}

impl Lease {
    pub fn job(&self) -> &CiJob {
        &self.job
    }
}

const MAX_INFRA_RETRIES: u32 = 2;

fn deadline(now: i64, ttl: i64) -> Result<i64> {
    ensure!(ttl > 0, "nonpositive lease");
    now.checked_add(ttl).context("lease overflow")
}

async fn save(db: &mut SqliteConnection, job: &CiJob) -> Result<()> {
    sqlx::query("UPDATE ci_jobs SET body=? WHERE id=?")
        .bind(Json(job))
        .bind(&job.job_id)
        .execute(db)
        .await?;
    Ok(())
}

async fn cancel(db: &mut SqliteConnection, id: &str) -> Result<u64> {
    let result = sqlx::query(
        "WITH RECURSIVE children(id) AS (
            SELECT id FROM ci_jobs WHERE json_extract(body,'$.speculation_parent_job_id')=?
            UNION ALL
            SELECT j.id FROM ci_jobs j JOIN children c
              ON json_extract(j.body,'$.speculation_parent_job_id')=c.id
         )
         UPDATE ci_jobs SET body=json_set(body,
             '$.state','cancelled_superseded','$.reason_code','LaneSuperseded',
             '$.worker_id',NULL,'$.lease_expires_at_ms',NULL)
         WHERE id IN (SELECT id FROM children)
           AND json_extract(body,'$.state')!='cancelled_superseded'",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(result.rows_affected())
}

impl CiSchedulerStore {
    /// Acquire the SQLite writer before reading capacity or checking a lease.
    async fn writer(&self) -> sqlx::Result<sqlx::Transaction<'static, sqlx::Sqlite>> {
        let begin = sqlx::SqlStr::from_static("BEGIN IMMEDIATE");
        sqlx::Transaction::begin(self.0.acquire().await?, Some(begin)).await
    }

    pub async fn enqueue_job(&self, j: &CiJob) -> Result<()> {
        ensure!(
            j.state == JobState::Queued
                && j.worker_id.is_none()
                && j.lease_expires_at_ms.is_none()
                && j.reason_code.is_none()
                && [
                    &j.job_id,
                    &j.repo,
                    &j.target_branch,
                    &j.candidate_oid,
                    &j.required_arch
                ]
                .iter()
                .all(|s| !s.is_empty()),
            "invalid queued job"
        );
        let mut tx = self.writer().await?;
        if let Some(parent) = &j.speculation_parent_job_id {
            let Json(p): Json<CiJob> = sqlx::query_scalar("SELECT body FROM ci_jobs WHERE id=?")
                .bind(parent)
                .fetch_one(&mut *tx)
                .await?;
            ensure!(
                p.repo == j.repo
                    && p.target_branch == j.target_branch
                    && !matches!(p.state, JobState::Failed | JobState::CancelledSuperseded),
                "invalid parent"
            );
        }
        sqlx::query("INSERT INTO ci_jobs(id,body) VALUES(?,?)")
            .bind(&j.job_id)
            .bind(Json(j))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn job(&self, id: &str) -> Result<CiJob> {
        let Json(job) = sqlx::query_scalar("SELECT body FROM ci_jobs WHERE id=?")
            .bind(id)
            .fetch_one(&self.0)
            .await?;
        Ok(job)
    }

    /// Serialize admission with the reservation, including other workers on this host.
    pub async fn claim_next_job(
        &self,
        worker_id: &str,
        telemetry: ArgusTelemetry,
        now_ms: i64,
        lease_ttl_ms: i64,
    ) -> Result<Option<Lease>> {
        let expires = deadline(now_ms, lease_ttl_ms)?;
        let mut tx = self.writer().await?;
        let Some(cap) = capacity(&mut tx, worker_id, telemetry, now_ms).await? else {
            tx.commit().await?;
            return Ok(None);
        };
        let row: Option<(Json<CiJob>, u32)> = sqlx::query_as(
            "SELECT body,retries FROM ci_jobs
             WHERE json_extract(body,'$.state')='queued' AND json_extract(body,'$.required_arch')=?
               AND (? OR json_extract(body,'$.weight')='light')
               AND NOT EXISTS (
                   SELECT value FROM json_each(body,'$.required_capabilities')
                   EXCEPT SELECT value FROM json_each(?)
               )
             ORDER BY json_extract(body,'$.priority') DESC,rowid LIMIT 1",
        )
        .bind(&cap.worker.arch)
        .bind(cap.heavy)
        .bind(Json(&cap.worker.capabilities))
        .fetch_optional(&mut *tx)
        .await?;
        let lease = if let Some((Json(mut job), attempt)) = row {
            job.state = JobState::Leased;
            job.worker_id = Some(worker_id.into());
            job.lease_expires_at_ms = Some(expires);
            job.reason_code = None;
            save(&mut tx, &job).await?;
            Some(Lease {
                job,
                attempt,
                nix_cores: cap.cores,
            })
        } else {
            None
        };
        tx.commit().await?;
        Ok(lease)
    }

    pub async fn renew_lease(&self, lease: &mut Lease, now: i64, ttl: i64) -> Result<()> {
        let expiry = deadline(now, ttl)?;
        self.update_lease(lease, now, Some(expiry), None).await?;
        lease.job.lease_expires_at_ms = Some(expiry);
        Ok(())
    }

    /// None means the exact candidate passed.
    pub async fn complete_job(
        &self,
        lease: &Lease,
        now: i64,
        failure: Option<ReasonCode>,
    ) -> Result<()> {
        self.update_lease(lease, now, None, failure).await
    }

    async fn update_lease(
        &self,
        lease: &Lease,
        now: i64,
        renew: Option<i64>,
        failure: Option<ReasonCode>,
    ) -> Result<()> {
        let mut tx = self.writer().await?;
        let (Json(mut job), attempt): (Json<CiJob>, u32) =
            sqlx::query_as("SELECT body,retries FROM ci_jobs WHERE id=?")
                .bind(&lease.job.job_id)
                .fetch_one(&mut *tx)
                .await?;
        ensure!(
            job == lease.job
                && job.state == JobState::Leased
                && lease.attempt == attempt
                && job.lease_expires_at_ms.is_some_and(|e| e > now),
            "stale lease"
        );
        if let Some(end) = renew {
            ensure!(
                Some(end) > job.lease_expires_at_ms,
                "renewal must extend lease"
            );
        } else {
            job.state = if failure.is_some() {
                cancel(&mut tx, &job.job_id).await?;
                JobState::Failed
            } else {
                JobState::Succeeded
            };
            job.worker_id = None;
            job.reason_code = failure;
        }
        job.lease_expires_at_ms = renew;
        save(&mut tx, &job).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn expire_stale_leases(&self, now_ms: i64) -> Result<usize> {
        let mut tx = self.writer().await?;
        let expired: Vec<(String, u32)> = sqlx::query_as(
            "UPDATE ci_jobs SET retries=retries+1,
                body=json_set(body,'$.worker_id',NULL,'$.lease_expires_at_ms',NULL,
                    '$.reason_code','WorkerLost',
                    '$.state',CASE WHEN retries<? THEN 'queued' ELSE 'failed' END)
             WHERE json_extract(body,'$.state')='leased'
               AND json_extract(body,'$.lease_expires_at_ms')<=?
             RETURNING id,retries",
        )
        .bind(MAX_INFRA_RETRIES)
        .bind(now_ms)
        .fetch_all(&mut *tx)
        .await?;
        for (id, retries) in &expired {
            if *retries > MAX_INFRA_RETRIES {
                cancel(&mut tx, id).await?;
            }
        }
        tx.commit().await?;
        Ok(expired.len())
    }

    pub async fn cancel_descendants(&self, parent_job_id: &str) -> Result<u64> {
        cancel(&mut *self.0.acquire().await?, parent_job_id).await
    }
}
