//! One in-memory train per queued canonical branch. Dropping the driver stops
//! all lanes, including any waiting for a worker.
use crate::store::{
    Store,
    ci::{Integrator, MergeTrain, TrainConfig, TrainEvent},
};
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::{self, File},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::task::{JoinHandle, JoinSet};

const TICK: Duration = Duration::from_secs(5);

pub(super) fn start(store: Option<&Store>) -> Option<JoinHandle<()>> {
    let root = PathBuf::from(std::env::var_os("MATRIX_CI_CANONICAL_ROOT")?);
    let store = store?.clone();
    store.ci_scheduler_store().ok()?;
    if !root.is_absolute() {
        tracing::warn!("CI canonical root must be absolute");
        return None;
    }
    let host = fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()?
        .trim()
        .to_owned();
    Some(tokio::spawn(run(store, root, host, TICK)))
}

async fn run(store: Store, root: PathBuf, host: String, tick: Duration) {
    let mut lanes = HashMap::new();
    let mut tasks = JoinSet::new();
    loop {
        while let Some(result) = tasks.try_join_next() {
            if let Err(error) = result {
                tracing::warn!(%error, "CI train stopped");
            }
        }
        lanes.retain(|_, task: &mut tokio::task::AbortHandle| !task.is_finished());
        match store.queued_ci_lanes().await {
            Err(error) => tracing::warn!(%error, "CI queue unavailable"),
            Ok(queued) => {
                for key in queued {
                    let (repo, branch) = key.clone();
                    if !repo
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                        || !repo
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                    {
                        continue;
                    }
                    lanes.entry(key).or_insert_with(|| {
                        let dir = root.join(format!("{repo}.git"));
                        let host = host.clone();
                        let store = store.clone();
                        tasks.spawn(async move {
                            if let Err(error) =
                                drive(&store, &dir, &host, &repo, &branch, tick).await
                            {
                                tracing::warn!(%repo, %branch, %error, "CI train suspended");
                            }
                        })
                    });
                }
            }
        }
        tokio::time::sleep(tick).await;
    }
}

#[derive(Deserialize)]
struct Authority {
    #[serde(alias = "authority_epoch")]
    epoch: u64,
    host: String,
    #[serde(alias = "expires_at")]
    expires: DateTime<Utc>,
    ready: Option<bool>,
    #[serde(default)]
    highest_seen: u64,
}

fn active_epoch(dir: &Path, host: &str) -> Option<u64> {
    let lease: Authority =
        serde_json::from_slice(&fs::read(dir.join("authority.json")).ok()?).ok()?;
    (lease.epoch > 0
        && lease.epoch >= lease.highest_seen
        && lease.ready != Some(false)
        && !host.is_empty()
        && lease.host == host
        && lease.expires > Utc::now())
    .then_some(lease.epoch)
}

fn writable_bare(dir: &Path) -> bool {
    dir.symlink_metadata()
        .is_ok_and(|m| m.is_dir() && !m.permissions().readonly())
        && std::process::Command::new("test")
            .arg("-w")
            .arg(dir)
            .status()
            .is_ok_and(|status| status.success())
        && std::process::Command::new("git")
            .arg("--git-dir")
            .arg(dir)
            .args(["rev-parse", "--is-bare-repository"])
            .output()
            .is_ok_and(|out| out.status.success() && out.stdout == b"true\n")
}

async fn drive(
    store: &Store,
    dir: &Path,
    host: &str,
    repo: &str,
    branch: &str,
    tick: Duration,
) -> Result<()> {
    if !writable_bare(dir) {
        return Ok(());
    }
    let Some(epoch) = active_epoch(dir, host) else {
        return Ok(());
    };
    // Use the canonical writer's lock to serialize with lease and role changes.
    let Ok(lock) = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join("authority.lock"))
    else {
        return Ok(());
    };
    let writer = Integrator {
        git_dir: dir,
        repo,
        target_branch: branch,
        authority_epoch: epoch,
    };
    let mut train = MergeTrain::new(
        store.ci_scheduler_store()?.clone(),
        writer,
        TrainConfig {
            batch_size_min: 1,
            ..Default::default()
        },
        "x86_64-linux".into(),
        vec![],
    )
    .await?;
    loop {
        if lock.try_lock().is_ok() {
            if active_epoch(dir, host) != Some(epoch) {
                return Ok(());
            }
            let event = train.poll().await?;
            match event {
                TrainEvent::Suspect(_) | TrainEvent::Escalate(_) => {
                    tracing::warn!(%repo, %branch, ?event, "CI train requires intervention");
                    lock.unlock()?;
                    // Do not repeatedly enqueue the same failing revisions.
                    let changes = store.change_store()?;
                    let failed = changes.list_eligible_queue(repo, branch).await?;
                    while !failed.is_empty()
                        && changes.list_eligible_queue(repo, branch).await? == failed
                    {
                        tokio::time::sleep(tick).await;
                    }
                    return Ok(());
                }
                TrainEvent::Idle | TrainEvent::Advanced(_) | TrainEvent::Waiting(_) => {
                    if active_epoch(dir, host) != Some(epoch) {
                        return Ok(());
                    }
                    let scheduled = train.schedule().await?;
                    if scheduled.is_none() && event == TrainEvent::Idle {
                        return Ok(());
                    }
                }
            }
            lock.unlock()?;
        }
        tokio::time::sleep(tick).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::ci::{ChangeRecord, ChangeState, RiskTier};
    use serde_json::{from_value, json};

    #[tokio::test]
    async fn ci_train_advances_only_verified_canonical_head() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let dir = root.join("demo.git");
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(root)
                .args([
                    "-c",
                    "user.name=test",
                    "-c",
                    "user.email=test@example.org",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "--allow-empty", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "-qb", "feature"]);
        fs::write(root.join("file"), "updated")?;
        git(&["add", "file"]);
        git(&["commit", "-qm", "revision"]);
        let revision = git(&["rev-parse", "HEAD"]);
        git(&["clone", "--bare", ".", "demo.git"]);
        let head = || git(&["--git-dir=demo.git", "rev-parse", "refs/heads/main"]);
        let lease = |seconds| {
            fs::write(
                dir.join("authority.json"),
                json!({
                    "authority_epoch":1,"host":"hawk","ready":true,"highest_seen":1,
                    "expires_at":Utc::now()+chrono::Duration::seconds(seconds)
                })
                .to_string(),
            )
        };
        let url = format!("sqlite://{}", root.join("ci.db").display());
        let store = Store::connect(&url, root.into()).await?;
        store.migrate().await?;
        let changes = store.change_store()?;
        changes
            .submit_change(&ChangeRecord {
                change_id: "c1".into(),
                repo: "demo".into(),
                target_branch: "main".into(),
                revision_oid: revision.clone(),
                current_revision: 1,
                intent: "update".into(),
                approved: false,
                risk_tier: RiskTier::Routine,
                state: ChangeState::Draft,
                owner_session_id: None,
                depends_on: vec![],
                vasco_spec: None,
            })
            .await?;
        let scheduler = store.ci_scheduler_store()?;
        scheduler
            .register_worker(
                &from_value(json!({
                    "worker_id":"w","host_id":"hawk","arch":"x86_64-linux","capabilities":[],
                    "max_nix_jobs":1,"max_nix_cores":2,"runtime_only":false
                }))?,
                Default::default(),
            )
            .await?;
        let tick = Duration::from_millis(20);
        lease(-60)?;
        drive(&store, &dir, "hawk", "demo", "main", tick).await?;
        assert_eq!(store.fleet_state(None).await?["jobs"], json!([]));
        lease(120)?;
        assert_eq!(active_epoch(&dir, "falcon"), None);
        let claim = async || {
            loop {
                let telemetry = from_value(json!({"cpu_free_ratio":0.9, "mem_available_gib":64.0,
                    "io_psi_avg10":0.0, "observed_at_ms":0}))?;
                if let Some(job) = scheduler.claim_next_job("w", telemetry, 0, 1000).await? {
                    return Ok::<_, anyhow::Error>(job);
                }
                tokio::time::sleep(tick).await;
            }
        };
        let exercise = async {
            let expire = async {
                let stale = claim().await?;
                lease(-60)?;
                scheduler.complete_job(&stale, 1, None).await?;
                Ok::<_, anyhow::Error>(stale)
            };
            let (_, stale) =
                tokio::try_join!(drive(&store, &dir, "hawk", "demo", "main", tick), expire)?;
            assert_eq!(head(), base);
            assert_eq!(changes.get_change("c1").await?.state, ChangeState::Queued);
            lease(120)?;
            let driver = tokio::spawn(run(store.clone(), root.into(), "hawk".into(), tick));
            let job = claim().await?;
            assert_ne!(stale.job().job_id, job.job().job_id);
            assert_eq!(head(), base);
            let candidate = job.job().candidate_oid.clone();
            assert_eq!(
                git(&["--git-dir=demo.git", "rev-parse", &format!("{candidate}^2")]),
                revision
            );
            scheduler.complete_job(&job, 1, None).await?;
            while changes.get_change("c1").await?.state != ChangeState::Integrated {
                tokio::time::sleep(tick).await;
            }
            driver.abort();
            assert_eq!(head(), candidate);
            assert_eq!(
                store.fleet_state(None).await?["jobs"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
            Ok::<_, anyhow::Error>(())
        };
        tokio::time::timeout(Duration::from_secs(15), exercise).await?
    }
}
