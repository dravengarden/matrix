use super::{StorageBackend, Store, observed_sql as sql};
pub use crate::change_registry::integrator::Integrator;
pub use crate::change_registry::{
    AtomicBundle, BundleError, ChangeRecord, ChangeState, ChangeStore, RevisionRecord, RiskTier,
};
pub use crate::ci_scheduler::{CiSchedulerStore, MergeTrain, TrainConfig, TrainEvent};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sqlx::{SqliteConnection, SqlitePool, types::Json};

pub(super) struct Stores {
    registry: ChangeStore,
    scheduler: CiSchedulerStore,
    pool: SqlitePool,
}

/// A duplicate ID is a registry conflict. Other driver errors must remain
/// observable as storage failures rather than being reported as invalid input.
pub fn storage_failure(error: &anyhow::Error) -> bool {
    error.downcast_ref::<sqlx::Error>().is_some_and(|err| {
        !err.as_database_error()
            .is_some_and(sqlx::error::DatabaseError::is_unique_violation)
    })
}

pub fn new_change_id() -> String {
    crate::model::short_id::mint_m("chg")
}

impl Store {
    pub(super) async fn init_ci(&self) -> Result<()> {
        if let StorageBackend::Sqlite(db) = &self.backend {
            self.ci
                .get_or_try_init(|| async {
                    Ok::<_, anyhow::Error>(Stores {
                        registry: ChangeStore::init_schema(&db.pool).await?,
                        scheduler: CiSchedulerStore::init_schema(&db.pool).await?,
                        pool: db.pool.clone(),
                    })
                })
                .await?;
        }
        Ok(())
    }
    fn ci(&self) -> Result<&Stores> {
        self.ci
            .get()
            .ok_or_else(|| anyhow::anyhow!("CI requires a migrated SQLite Store"))
    }
    pub fn change_store(&self) -> Result<&ChangeStore> {
        Ok(&self.ci()?.registry)
    }
    pub fn ci_scheduler_store(&self) -> Result<&CiSchedulerStore> {
        Ok(&self.ci()?.scheduler)
    }

    pub async fn ci_revise(&self, id: &str, oid: String) -> Result<ChangeRecord> {
        let store = self.change_store()?;
        let c = store.get_change(id).await?;
        ensure!(
            !matches!(c.state, ChangeState::Integrated | ChangeState::Withdrawn),
            "inactive change"
        );
        let next = c
            .current_revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("revision overflow"))?;
        let revision = |number, oid| RevisionRecord {
            change_id: id.into(),
            revision: number,
            oid,
            ref_name: format!("refs/changes/{id}/{number}"),
            patch_id: String::new(),
            created_at_ms: chrono::Utc::now().timestamp_millis(),
        };
        // submit_change can carry revision one inline. Preserve that OID before
        // replacing the snapshot. A concurrent reviser may already have archived it.
        if c.current_revision == 1 {
            sql::query(
                "INSERT INTO registry_revisions(id,revision,body) VALUES (?,1,?)
                        ON CONFLICT(id,revision) DO NOTHING",
            )
            .bind(id)
            .bind(Json(revision(1, c.revision_oid)))
            .execute(&self.ci()?.pool)
            .await?;
        }
        store.submit_revision(&revision(next, oid)).await?;
        store.get_change(id).await
    }

    pub async fn ci_withdraw(&self, id: &str) -> Result<ChangeRecord> {
        let mut tx = sql::immediate(&self.ci()?.pool, "ci::withdraw").await?;
        let Json(mut c): Json<ChangeRecord> =
            sql::query_scalar("SELECT body FROM registry_changes WHERE id=?")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| BundleError::MissingChange(id.into()))?;
        ensure!(c.state != ChangeState::Integrated, "already integrated");
        c.state = ChangeState::Withdrawn;
        sql::query("UPDATE registry_changes SET body=? WHERE id=?")
            .bind(Json(&c))
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sql::commit(tx).await?;
        Ok(c)
    }

    /// Train discovery must not be truncated by the fleet snapshot limit.
    pub async fn queued_ci_lanes(&self) -> Result<Vec<(String, String)>> {
        Ok(sql::query_as(
            "SELECT DISTINCT repo, branch FROM registry_changes
             WHERE json_extract(body,'$.state')='Queued'",
        )
        .fetch_all(&self.ci()?.pool)
        .await?)
    }

    pub async fn list_changes(
        &self,
        repo: Option<&str>,
        state: Option<ChangeState>,
    ) -> Result<Vec<ChangeRecord>> {
        changes(&mut *self.ci()?.pool.acquire().await?, repo, state).await
    }

    /// One SQLite snapshot. Train instances are in memory, so summarize durable
    /// job states per lane without advancing a train or expiring leases.
    pub async fn fleet_state(&self, repo: Option<&str>) -> Result<Value> {
        let mut tx = sql::begin(&self.ci()?.pool).await?;
        let changes = changes(&mut tx, repo, None).await?;
        let jobs: Vec<Json<Value>> = sql::query_scalar(
            "SELECT body FROM ci_jobs
           WHERE ?1 IS NULL OR json_extract(body,'$.repo')=?1 ORDER BY rowid DESC LIMIT 500",
        )
        .bind(repo)
        .fetch_all(&mut *tx)
        .await?;
        let workers: Vec<Json<Value>> =
            sql::query_scalar("SELECT registration FROM ci_workers ORDER BY id LIMIT 500")
                .fetch_all(&mut *tx)
                .await?;
        let hosts: Vec<Json<Value>> = sql::query_scalar(
            "SELECT json_object('host_id',host,'policy',json(policy),
                'runtime_only',json(iif(runtime_only,'true','false')),
                'max_nix_jobs',jobs,'max_nix_cores',cores)
            FROM ci_hosts ORDER BY host LIMIT 500",
        )
        .fetch_all(&mut *tx)
        .await?;
        let train: Vec<Json<Value>> = sql::query_scalar(
            "WITH jobs AS (
                SELECT json_extract(body,'$.repo') AS repo,
                       json_extract(body,'$.target_branch') AS branch,
                       json_extract(body,'$.state') AS state FROM ci_jobs
            )
            SELECT json_object('repo',repo,'target_branch',branch,'state',state,'count',count(*))
            FROM jobs WHERE ?1 IS NULL OR repo=?1
            GROUP BY repo,branch,state ORDER BY repo,branch,state LIMIT 500",
        )
        .bind(repo)
        .fetch_all(&mut *tx)
        .await?;
        sql::commit(tx).await?;
        Ok(
            json!({"changes":changes,"jobs":jobs,"workers":workers,"hosts":hosts,"train":train,"limit":500}),
        )
    }
}
async fn changes(
    db: &mut SqliteConnection,
    repo: Option<&str>,
    state: Option<ChangeState>,
) -> Result<Vec<ChangeRecord>> {
    let rows: Vec<Json<ChangeRecord>> = sql::query_scalar(
        "SELECT body FROM registry_changes
        WHERE (?1 IS NULL OR repo=?1) AND (?2 IS NULL OR json_extract(body,'$.state')=?2)
        ORDER BY rowid DESC LIMIT 500",
    )
    .bind(repo)
    .bind(state.map(|s| format!("{s:?}")))
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

#[cfg(test)]
#[tokio::test]
async fn ci_schema_reopens_without_losing_registrations() {
    use crate::ci_scheduler::{
        CiJob, HeadroomPolicy, JobKind, JobState, Weight, WorkerRegistration,
    };
    let tmp = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", tmp.path().join("ci.db").display());
    let store = Store::connect(&url, tmp.path().into()).await.unwrap();
    store.migrate().await.unwrap();
    let worker = WorkerRegistration {
        worker_id: "worker".into(),
        host_id: "host".into(),
        arch: "x86_64-linux".into(),
        capabilities: vec![],
        max_nix_jobs: 1,
        max_nix_cores: 2,
        runtime_only: false,
    };
    store
        .ci_scheduler_store()
        .unwrap()
        .register_worker(&worker, HeadroomPolicy::default())
        .await
        .unwrap();
    store
        .ci_scheduler_store()
        .unwrap()
        .enqueue_job(&CiJob {
            job_id: "job".into(),
            repo: "demo".into(),
            candidate_oid: "a".repeat(40),
            target_branch: "main".into(),
            kind: JobKind::GateSlice,
            required_arch: worker.arch,
            required_capabilities: vec![],
            weight: Weight::Light,
            priority: 1,
            speculation_parent_job_id: None,
            state: JobState::Queued,
            worker_id: None,
            lease_expires_at_ms: None,
            reason_code: None,
        })
        .await
        .unwrap();
    drop(store);
    let store = Store::connect(&url, tmp.path().into()).await.unwrap();
    store.migrate().await.unwrap();
    assert!(store.change_store().is_ok());
    let snapshot = store.fleet_state(None).await.unwrap();
    assert_eq!(snapshot["jobs"][0]["job_id"], "job");
    assert_eq!(snapshot["train"][0]["count"], 1);
    assert_eq!(
        store.fleet_state(Some("other")).await.unwrap()["jobs"],
        json!([])
    );
    assert_eq!(snapshot["workers"][0]["worker_id"], "worker");
    assert_eq!(snapshot["hosts"][0]["host_id"], "host");
}
