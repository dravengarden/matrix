//! Single-owner coordinator. Git plumbing is blocking, as in the registry.
//! Only the head can advance. Diagnostics never authorize integration.
use super::{CiJob, CiSchedulerStore, JobKind, JobState, ReasonCode, Weight};
use crate::{
    change_registry::{
        AtomicBundle, ChangeRecord, ChangeStore,
        integrator::{
            BisectPlan, Candidate, Integrator as SingleWriterIntegrator, plan_bisect_splits,
        },
    },
    model::short_id,
};
use anyhow::{Result, ensure};
use sqlx::types::Json;
use std::{collections::VecDeque, process::Command};

#[derive(Clone, Copy, Debug)]
pub struct TrainConfig {
    pub batch_size_min: usize,
    pub batch_size_max: usize,
    pub speculation_depth: usize,
    pub max_bisect_runs: usize,
}
impl Default for TrainConfig {
    fn default() -> Self {
        Self {
            batch_size_min: 2,
            batch_size_max: 4,
            speculation_depth: 2,
            max_bisect_runs: 3,
        }
    }
}

struct Batch {
    candidate: Candidate,
    job_id: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TrainEvent {
    Idle,
    Waiting(String),
    Advanced(String),
    Suspect(String),
    Escalate(ReasonCode),
}

pub struct MergeTrain<'a> {
    store: CiSchedulerStore,
    changes: ChangeStore,
    writer: SingleWriterIntegrator<'a>,
    config: TrainConfig,
    arch: String,
    capabilities: Vec<String>,
    batches: VecDeque<Batch>,
    diagnostic: Option<String>,
    outcomes: Vec<bool>,
}

impl<'a> MergeTrain<'a> {
    pub async fn new(
        store: CiSchedulerStore,
        writer: SingleWriterIntegrator<'a>,
        config: TrainConfig,
        arch: String,
        capabilities: Vec<String>,
    ) -> Result<Self> {
        ensure!(
            (1..=8).contains(&config.batch_size_max)
                && (1..=config.batch_size_max).contains(&config.batch_size_min)
                && (1..=2).contains(&config.speculation_depth)
                && config.max_bisect_runs <= 3
                && !arch.is_empty(),
            "invalid train configuration"
        );
        let changes = ChangeStore::init_schema(&store.0).await?;
        Ok(Self {
            store,
            changes,
            writer,
            config,
            arch,
            capabilities,
            batches: VecDeque::new(),
            diagnostic: None,
            outcomes: vec![],
        })
    }

    /// Add at most one batch. Preserve the tested prefix and never split an atomic bundle.
    pub async fn schedule(&mut self) -> Result<Option<String>> {
        if self.batches.len() >= self.config.speculation_depth {
            return Ok(None);
        }
        let mut queue = self
            .changes
            .list_eligible_queue(self.writer.repo, self.writer.target_branch)
            .await?;
        let parent = self.batches.back();
        if let Some(p) = parent {
            if !matches!(
                self.store.job(&p.job_id).await?.state,
                JobState::Queued | JobState::Leased
            ) {
                return Ok(None);
            }
            ensure!(queue.starts_with(p.candidate.changes()), "stale train head");
            queue.drain(..p.candidate.changes().len());
        }
        let bundles: Vec<Json<AtomicBundle>> =
            sqlx::query_scalar("SELECT body FROM registry_bundles WHERE repo=? AND branch=?")
                .bind(self.writer.repo)
                .bind(self.writer.target_branch)
                .fetch_all(&self.store.0)
                .await?;
        let mut len = queue.len().min(self.config.batch_size_max);
        while len >= self.config.batch_size_min
            && bundles.iter().any(|b| {
                let n = queue[..len]
                    .iter()
                    .filter(|c| b.change_ids.contains(&c.change_id))
                    .count();
                n > 0 && n < b.change_ids.len()
            })
        {
            len -= 1;
        }
        if len < self.config.batch_size_min {
            return Ok(None);
        }
        let candidate = match parent {
            Some(p) => self.on_parent(p.candidate.commit_oid(), &queue[..len])?,
            None => self.writer.build_candidate(&queue[..len])?,
        };
        let job_id = self
            .enqueue(
                &candidate,
                JobKind::GateSlice,
                parent.map(|p| p.job_id.clone()),
            )
            .await?;
        self.batches.push_back(Batch {
            candidate,
            job_id: job_id.clone(),
        });
        Ok(Some(job_id))
    }

    /// Give the registry's branch-based builder a private ref namespace while
    /// writing objects directly to the lane's bare object database.
    fn on_parent(&self, oid: &str, changes: &[ChangeRecord]) -> Result<Candidate> {
        let tmp = tempfile::tempdir()?;
        let format = if oid.len() == 64 { "sha256" } else { "sha1" };
        let init = Command::new("git")
            .args([
                "init",
                "--bare",
                "--quiet",
                "--template=",
                &format!("--object-format={format}"),
            ])
            .arg(tmp.path())
            .output()?;
        ensure!(
            init.status.success(),
            "cannot initialize speculative repository"
        );
        let objects = tmp.path().join("objects");
        std::fs::remove_dir_all(&objects)?;
        std::os::unix::fs::symlink(self.writer.git_dir.join("objects").canonicalize()?, objects)?;
        let branch = format!("refs/heads/{}", self.writer.target_branch);
        let update = Command::new("git")
            .arg("--git-dir")
            .arg(tmp.path())
            .env_remove("GIT_NAMESPACE")
            .args(["update-ref", &branch, oid])
            .output()?;
        ensure!(update.status.success(), "cannot stage speculative parent");
        SingleWriterIntegrator {
            git_dir: tmp.path(),
            ..self.writer
        }
        .build_candidate(changes)
    }

    async fn enqueue(
        &self,
        c: &Candidate,
        kind: JobKind,
        parent: Option<String>,
    ) -> Result<String> {
        // A repeated build in the same Git timestamp second can produce the same OID.
        if let Err(error) = self.changes.record_candidate(c).await {
            let recorded: Option<String> =
                sqlx::query_scalar("SELECT body FROM registry_candidates WHERE repo=? AND oid=?")
                    .bind(self.writer.repo)
                    .bind(c.commit_oid())
                    .fetch_optional(&self.store.0)
                    .await?;
            if recorded != Some(serde_json::to_string(c)?) {
                return Err(error);
            }
        }
        let id = short_id::mint_l("job");
        self.store
            .enqueue_job(&CiJob {
                job_id: id.clone(),
                repo: self.writer.repo.into(),
                target_branch: self.writer.target_branch.into(),
                candidate_oid: c.commit_oid().into(),
                kind,
                required_arch: self.arch.clone(),
                required_capabilities: self.capabilities.clone(),
                weight: Weight::Heavy,
                priority: if parent.is_some() { 0 } else { 1 },
                speculation_parent_job_id: parent,
                state: JobState::Queued,
                worker_id: None,
                lease_expires_at_ms: None,
                reason_code: None,
            })
            .await?;
        Ok(id)
    }

    /// Poll the head and, on a gate failure, dispatch one prefix test at a time.
    pub async fn poll(&mut self) -> Result<TrainEvent> {
        let Some(head) = self.batches.front() else {
            return Ok(TrainEvent::Idle);
        };
        let job = self.store.job(&head.job_id).await?;
        ensure!(
            job.candidate_oid == head.candidate.commit_oid(),
            "wrong candidate"
        );
        match job.state {
            JobState::Queued | JobState::Leased => return Ok(TrainEvent::Waiting(job.job_id)),
            JobState::Succeeded => {
                if let Err(error) = self
                    .changes
                    .advance_verified(&self.writer, &head.candidate)
                    .await
                {
                    self.store.cancel_descendants(&head.job_id).await?;
                    self.batches.clear();
                    return Err(error);
                }
                self.batches.pop_front();
                return Ok(TrainEvent::Advanced(job.candidate_oid));
            }
            JobState::Failed | JobState::CancelledSuperseded => {}
        }
        // The queue invalidates the whole speculative subtree atomically on failure.
        self.batches.truncate(1);
        let reason = job.reason_code.unwrap_or(ReasonCode::PolicyMismatch);
        if reason != ReasonCode::GateFailed {
            return Ok(self.finish(TrainEvent::Escalate(reason)));
        }
        if let Some(id) = &self.diagnostic {
            let test = self.store.job(id).await?;
            match test.state {
                JobState::Queued | JobState::Leased => return Ok(TrainEvent::Waiting(id.clone())),
                JobState::Succeeded => self.outcomes.push(true),
                JobState::Failed if test.reason_code == Some(ReasonCode::GateFailed) => {
                    self.outcomes.push(false)
                }
                _ => {
                    return Ok(self.finish(TrainEvent::Escalate(
                        test.reason_code.unwrap_or(ReasonCode::PolicyMismatch),
                    )));
                }
            }
            self.diagnostic = None;
        }
        let failed = &self.batches[0].candidate;
        match plan_bisect_splits(failed.changes().len(), &self.outcomes) {
            BisectPlan::Suspect(index) => {
                let id = failed.changes()[index].change_id.clone();
                Ok(self.finish(TrainEvent::Suspect(id)))
            }
            BisectPlan::TestPrefix(n) if self.outcomes.len() < self.config.max_bisect_runs => {
                let prefix = self.writer.build_candidate(&failed.changes()[..n])?;
                if prefix.base_oid() != failed.base_oid() {
                    return Ok(self.finish(TrainEvent::Escalate(ReasonCode::LaneSuperseded)));
                }
                let id = self.enqueue(&prefix, JobKind::Bisect, None).await?;
                self.diagnostic = Some(id.clone());
                Ok(TrainEvent::Waiting(id))
            }
            _ => Ok(self.finish(TrainEvent::Escalate(ReasonCode::GateFailed))),
        }
    }

    fn finish(&mut self, event: TrainEvent) -> TrainEvent {
        self.batches.clear();
        self.diagnostic = None;
        self.outcomes.clear();
        event
    }
}
