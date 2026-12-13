use super::CiSchedulerStore;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx::{SqliteConnection, types::Json};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkerRegistration {
    pub worker_id: String,
    pub host_id: String,
    pub arch: String,
    pub capabilities: Vec<String>,
    pub max_nix_jobs: u32,
    pub max_nix_cores: u32,
    pub runtime_only: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct ArgusTelemetry {
    pub cpu_free_ratio: f64,
    pub mem_available_gib: f64,
    pub io_psi_avg10: f64,
    pub interactive_p99_ms: Option<f64>,
    pub observed_at_ms: i64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct HeadroomPolicy {
    pub min_cpu_free_ratio: f64,
    pub min_mem_available_gib: f64,
    pub max_io_psi_avg10: f64,
    pub max_concurrent_heavy_jobs: u32,
}

impl Default for HeadroomPolicy {
    fn default() -> Self {
        Self {
            min_cpu_free_ratio: 0.35,
            min_mem_available_gib: 32.,
            max_io_psi_avg10: 5.,
            max_concurrent_heavy_jobs: 2,
        }
    }
}

impl HeadroomPolicy {
    fn admits(self, t: ArgusTelemetry, now: i64) -> bool {
        (0..=30_000).contains(&now.saturating_sub(t.observed_at_ms))
            && (self.min_cpu_free_ratio..=1.).contains(&t.cpu_free_ratio)
            && t.mem_available_gib.is_finite()
            && t.mem_available_gib >= self.min_mem_available_gib
            && (0.0..=self.max_io_psi_avg10).contains(&t.io_psi_avg10)
            && t.interactive_p99_ms
                .is_none_or(|ms| (0.0..=100.).contains(&ms))
    }
}

impl CiSchedulerStore {
    /// Host limits are shared across worker identities and immutable on registration.
    pub async fn register_worker(&self, w: &WorkerRegistration, p: HeadroomPolicy) -> Result<()> {
        ensure!(
            !w.worker_id.is_empty()
                && !w.host_id.is_empty()
                && !w.arch.is_empty()
                && (w.runtime_only
                    || (w.max_nix_jobs > 0
                        && w.max_nix_cores > 0
                        && !w.host_id.eq_ignore_ascii_case("ovh")))
                && (0.0..=1.).contains(&p.min_cpu_free_ratio)
                && p.min_mem_available_gib.is_finite()
                && p.min_mem_available_gib >= 0.
                && (0.0..=100.).contains(&p.max_io_psi_avg10),
            "invalid worker or host policy"
        );
        let mut tx = self.0.begin().await?;
        sqlx::query("INSERT INTO ci_hosts VALUES(?,?,?,?,?) ON CONFLICT(host) DO NOTHING")
            .bind(&w.host_id)
            .bind(Json(p))
            .bind(w.runtime_only)
            .bind(w.max_nix_jobs)
            .bind(w.max_nix_cores)
            .execute(&mut *tx)
            .await?;
        let host: (Json<HeadroomPolicy>, bool, u32, u32) =
            sqlx::query_as("SELECT policy,runtime_only,jobs,cores FROM ci_hosts WHERE host=?")
                .bind(&w.host_id)
                .fetch_one(&mut *tx)
                .await?;
        ensure!(
            host == (Json(p), w.runtime_only, w.max_nix_jobs, w.max_nix_cores),
            "host limits mismatch"
        );
        sqlx::query("INSERT INTO ci_workers VALUES(?,?,?) ON CONFLICT(id) DO NOTHING")
            .bind(&w.worker_id)
            .bind(&w.host_id)
            .bind(Json(w))
            .execute(&mut *tx)
            .await?;
        let Json(existing): Json<WorkerRegistration> =
            sqlx::query_scalar("SELECT registration FROM ci_workers WHERE id=?")
                .bind(&w.worker_id)
                .fetch_one(&mut *tx)
                .await?;
        ensure!(existing == *w, "worker identity mismatch");
        tx.commit().await?;
        Ok(())
    }
}

pub(super) struct Capacity {
    pub worker: WorkerRegistration,
    pub heavy: bool,
    pub cores: u32,
}

pub(super) async fn capacity(
    db: &mut SqliteConnection,
    id: &str,
    t: ArgusTelemetry,
    now: i64,
) -> Result<Option<Capacity>> {
    let (Json(worker), Json(policy)): (Json<WorkerRegistration>, Json<HeadroomPolicy>) =
        sqlx::query_as(
            "SELECT registration,policy FROM ci_workers JOIN ci_hosts USING(host) WHERE id=?",
        )
        .bind(id)
        .fetch_one(&mut *db)
        .await?;
    if worker.runtime_only || !policy.admits(t, now) {
        return Ok(None);
    }
    let (active, heavy): (u32, u32) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE json_extract(body,'$.weight')='heavy')
         FROM ci_jobs JOIN ci_workers ON ci_workers.id=json_extract(body,'$.worker_id')
         WHERE host=? AND json_extract(body,'$.state')='leased'
           AND json_extract(body,'$.lease_expires_at_ms')>?",
    )
    .bind(&worker.host_id)
    .bind(now)
    .fetch_one(db)
    .await?;
    let slots = worker.max_nix_jobs.min(worker.max_nix_cores);
    Ok((active < slots).then_some(Capacity {
        cores: worker.max_nix_cores / slots,
        worker,
        heavy: heavy < policy.max_concurrent_heavy_jobs,
    }))
}
