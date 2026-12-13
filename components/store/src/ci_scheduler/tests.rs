use super::*;
use crate::change_registry::{
    ChangeRecord, ChangeState, ChangeStore, RiskTier, integrator::Integrator,
};
use anyhow::Result;
use sqlx::sqlite::SqlitePoolOptions;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

async fn setup() -> Result<CiSchedulerStore> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    let store = CiSchedulerStore::init_schema(&pool).await?;
    for id in ["hawk", "falcon", "ovh", "second"] {
        store
            .register_worker(
                &WorkerRegistration {
                    worker_id: id.into(),
                    host_id: if id == "second" { "hawk" } else { id }.into(),
                    arch: "x86_64".into(),
                    capabilities: if id == "falcon" {
                        vec!["android_sdk".into()]
                    } else {
                        vec![]
                    },
                    max_nix_jobs: 3,
                    max_nix_cores: 8,
                    runtime_only: id == "ovh",
                },
                HeadroomPolicy::default(),
            )
            .await?;
    }
    Ok(store)
}

fn sample() -> ArgusTelemetry {
    ArgusTelemetry {
        cpu_free_ratio: 0.8,
        mem_available_gib: 64.,
        io_psi_avg10: 0.,
        interactive_p99_ms: None,
        observed_at_ms: 0,
    }
}

fn job(id: &str) -> CiJob {
    CiJob {
        job_id: id.into(),
        repo: "project".into(),
        candidate_oid: "a".repeat(40),
        target_branch: "main".into(),
        kind: JobKind::NixBuild,
        required_arch: "x86_64".into(),
        required_capabilities: vec![],
        weight: Weight::Heavy,
        priority: 0,
        speculation_parent_job_id: None,
        state: JobState::Queued,
        worker_id: None,
        lease_expires_at_ms: None,
        reason_code: None,
    }
}

async fn pull(store: &CiSchedulerStore, id: &str, now: i64) -> Lease {
    store
        .claim_next_job(id, sample(), now, 10)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn pressure_spills_to_falcon_and_runtime_hosts_never_claim() -> Result<()> {
    let store = setup().await?;
    store.enqueue_job(&job("gate")).await?;
    for t in [
        ArgusTelemetry {
            interactive_p99_ms: Some(250.),
            ..sample()
        },
        ArgusTelemetry {
            mem_available_gib: 31.,
            ..sample()
        },
        ArgusTelemetry {
            cpu_free_ratio: 0.34,
            ..sample()
        },
        ArgusTelemetry {
            io_psi_avg10: 7.,
            ..sample()
        },
        ArgusTelemetry {
            cpu_free_ratio: f64::NAN,
            ..sample()
        },
        ArgusTelemetry {
            observed_at_ms: -31000,
            ..sample()
        },
        ArgusTelemetry {
            observed_at_ms: 1,
            ..sample()
        },
    ] {
        assert!(store.claim_next_job("hawk", t, 0, 10).await?.is_none());
    }
    assert!(
        store
            .claim_next_job("ovh", sample(), 0, 10)
            .await?
            .is_none()
    );
    assert_eq!(pull(&store, "falcon", 0).await.job().job_id, "gate");
    Ok(())
}

#[tokio::test]
async fn capability_priority_fifo_and_host_wide_budget() -> Result<()> {
    let s = setup().await?;
    for j in [
        CiJob {
            priority: 10,
            required_arch: "aarch64".into(),
            ..job("arm")
        },
        CiJob {
            priority: 9,
            required_capabilities: vec!["android_sdk".into()],
            ..job("android")
        },
        job("first"),
        job("second"),
        CiJob {
            priority: 2,
            ..job("urgent")
        },
        CiJob {
            weight: Weight::Light,
            ..job("light")
        },
        CiJob {
            weight: Weight::Light,
            ..job("extra")
        },
    ] {
        s.enqueue_job(&j).await?;
    }
    let first = pull(&s, "hawk", 0).await;
    assert_eq!(first.job().job_id, "urgent");
    assert_eq!(first.nix_cores, 2);
    assert_eq!(pull(&s, "falcon", 0).await.job().job_id, "android");
    assert_eq!(pull(&s, "second", 0).await.job().job_id, "first");
    assert_eq!(pull(&s, "hawk", 0).await.job().job_id, "light");
    assert!(s.claim_next_job("second", sample(), 0, 10).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn expiry_fences_stale_results_and_bounds_retries() -> Result<()> {
    let s = setup().await?;
    s.enqueue_job(&job("a")).await?;
    let mut old = pull(&s, "hawk", 0).await;
    s.renew_lease(&mut old, 5, 10).await?;
    assert_eq!(s.expire_stale_leases(10).await?, 0);
    assert!(s.complete_job(&old, 15, None).await.is_err());
    for now in [15, 25] {
        assert_eq!(s.expire_stale_leases(now).await?, 1);
        let j = s.job("a").await?;
        assert_eq!(j.state, JobState::Queued);
        assert_eq!(j.reason_code, Some(ReasonCode::WorkerLost));
        let new = pull(&s, "hawk", now).await;
        assert_eq!(new.job().job_id, "a");
        assert!(s.complete_job(&old, now, None).await.is_err());
    }
    assert_eq!(s.expire_stale_leases(35).await?, 1);
    assert_eq!(s.job("a").await?.state, JobState::Failed);
    Ok(())
}

fn git(dir: &Path, args: &[&str], input: &str) -> String {
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@matrix.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@matrix.invalid")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

async fn train<'a>(s: &CiSchedulerStore, dir: &'a Path) -> Result<(MergeTrain<'a>, ChangeStore)> {
    let changes = ChangeStore::init_schema(&s.0).await?;
    git(dir, &["init", "--bare", "-b", "main"], "");
    let tree = git(dir, &["mktree"], "");
    let base = git(dir, &["commit-tree", &tree, "-m", "base"], "");
    git(dir, &["update-ref", "HEAD", &base], "");
    for id in ["high", "a", "critical", "b", "c", "d", "e", "f"] {
        let blob = git(dir, &["hash-object", "-w", "--stdin"], id);
        let tree = git(dir, &["mktree"], &format!("100644 blob {blob}\t{id}\n"));
        let revision_oid = git(dir, &["commit-tree", &tree, "-p", &base, "-m", id], "");
        changes
            .submit_change(&ChangeRecord {
                change_id: id.into(),
                repo: "project".into(),
                target_branch: "main".into(),
                intent: id.into(),
                current_revision: 1,
                revision_oid,
                depends_on: vec![],
                vasco_spec: None,
                risk_tier: match id {
                    "high" => RiskTier::High,
                    "critical" => RiskTier::Critical,
                    _ => RiskTier::Routine,
                },
                approved: false,
                state: ChangeState::Submitted,
                owner_session_id: None,
            })
            .await?;
    }
    let writer = Integrator {
        git_dir: dir,
        repo: "project",
        target_branch: "main",
        authority_epoch: 1,
    };
    Ok((
        MergeTrain::new(
            s.clone(),
            writer,
            TrainConfig::default(),
            "x86_64".into(),
            vec![],
        )
        .await?,
        changes,
    ))
}

#[tokio::test]
async fn depth_two_advances_exact_commits_in_order_around_holds() -> Result<()> {
    let s = setup().await?;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let (mut t, changes) = train(&s, dir).await?;
    let base = git(dir, &["rev-parse", "HEAD"], "");
    let head = t.schedule().await?.unwrap();
    let one = pull(&s, "hawk", 0).await;
    let tail = t.schedule().await?.unwrap();
    let two = pull(&s, "falcon", 0).await;
    assert_eq!(two.job().job_id, tail);
    assert_eq!(two.job().speculation_parent_job_id, Some(head.clone()));
    assert!(t.schedule().await?.is_none());
    assert_eq!(
        git(
            dir,
            &["rev-parse", &format!("{}~2", two.job().candidate_oid)],
            ""
        ),
        one.job().candidate_oid
    );
    s.complete_job(&two, 1, None).await?;
    assert_eq!(t.poll().await?, TrainEvent::Waiting(head));
    assert_eq!(git(dir, &["rev-parse", "HEAD"], ""), base);
    s.complete_job(&one, 2, None).await?;
    for lease in [one, two] {
        assert_eq!(
            t.poll().await?,
            TrainEvent::Advanced(lease.job().candidate_oid.clone())
        );
        assert_eq!(
            git(dir, &["rev-parse", "HEAD"], ""),
            lease.job().candidate_oid
        );
    }
    assert_eq!(
        git(dir, &["ls-tree", "--name-only", "HEAD"], ""),
        "a\nb\nc\nd\ne\nf"
    );
    for id in ["high", "critical"] {
        assert_eq!(changes.get_change(id).await?.state, ChangeState::Holding);
    }
    assert_eq!(
        changes.get_change("f").await?.state,
        ChangeState::Integrated
    );
    Ok(())
}

#[tokio::test]
async fn failure_invalidates_leased_tail_and_bisects_by_change_id() -> Result<()> {
    let s = setup().await?;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let (mut t, _) = train(&s, dir).await?;
    let base = git(dir, &["rev-parse", "HEAD"], "");
    t.schedule().await?;
    t.schedule().await?;
    let one = pull(&s, "hawk", 0).await;
    let two = pull(&s, "falcon", 0).await;
    s.complete_job(&one, 1, Some(ReasonCode::GateFailed))
        .await?;
    let cancelled = s.job(&two.job().job_id).await?;
    assert_eq!(cancelled.state, JobState::CancelledSuperseded);
    assert_eq!(cancelled.reason_code, Some(ReasonCode::LaneSuperseded));
    assert!(s.complete_job(&two, 2, None).await.is_err());
    for _ in 0..2 {
        let event = t.poll().await?;
        let lease = pull(&s, "hawk", 2).await;
        assert_eq!(event, TrainEvent::Waiting(lease.job().job_id.clone()));
        assert_eq!(lease.job().kind, JobKind::Bisect);
        let files = git(
            dir,
            &["ls-tree", "--name-only", &lease.job().candidate_oid],
            "",
        );
        s.complete_job(
            &lease,
            3,
            files.contains('c').then_some(ReasonCode::GateFailed),
        )
        .await?;
    }
    assert_eq!(t.poll().await?, TrainEvent::Suspect("c".into()));
    assert_eq!(git(dir, &["rev-parse", "HEAD"], ""), base);
    Ok(())
}

#[tokio::test]
async fn stale_base_fails_cas_and_discards_even_passed_tail() -> Result<()> {
    let s = setup().await?;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let (mut t, changes) = train(&s, dir).await?;
    t.schedule().await?;
    let tail = t.schedule().await?.unwrap();
    for _ in 0..2 {
        s.complete_job(&pull(&s, "hawk", 0).await, 1, None).await?;
    }
    let other = changes.get_change("a").await?.revision_oid;
    git(dir, &["update-ref", "HEAD", &other], "");
    assert!(t.poll().await.is_err());
    assert_eq!(git(dir, &["rev-parse", "HEAD"], ""), other);
    assert_eq!(changes.get_change("a").await?.state, ChangeState::Queued);
    assert_eq!(s.job(&tail).await?.state, JobState::CancelledSuperseded);
    Ok(())
}

#[tokio::test]
async fn competing_pulls_and_recursive_cancellation() -> Result<()> {
    let s = setup().await?;
    s.enqueue_job(&job("root")).await?;
    let (hawk, falcon) = tokio::try_join!(
        s.claim_next_job("hawk", sample(), 0, 10),
        s.claim_next_job("falcon", sample(), 0, 10)
    )?;
    assert_ne!(hawk.is_some(), falcon.is_some());
    for (id, parent) in [("child", "root"), ("grandchild", "child")] {
        s.enqueue_job(&CiJob {
            speculation_parent_job_id: Some(parent.into()),
            ..job(id)
        })
        .await?;
    }
    s.enqueue_job(&job("independent")).await?;
    assert_eq!(s.cancel_descendants("root").await?, 2);
    assert_eq!(s.cancel_descendants("root").await?, 0);
    assert_eq!(s.job("root").await?.state, JobState::Leased);
    assert_eq!(
        s.job("grandchild").await?.reason_code,
        Some(ReasonCode::LaneSuperseded)
    );
    assert_eq!(pull(&s, "hawk", 1).await.job().job_id, "independent");
    Ok(())
}

#[tokio::test]
async fn batch_boundary_preserves_atomic_bundle() -> Result<()> {
    let s = setup().await?;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let (mut t, changes) = train(&s, dir).await?;
    changes
        .submit_bundle(&crate::change_registry::AtomicBundle {
            bundle_id: "bundle".into(),
            planner_session_id: "owner".into(),
            repo: "project".into(),
            target_branch: "main".into(),
            change_ids: vec!["d".into(), "e".into()],
        })
        .await?;
    let head = s.job(&t.schedule().await?.unwrap()).await?;
    let tail = s.job(&t.schedule().await?.unwrap()).await?;
    assert_eq!(
        git(dir, &["ls-tree", "--name-only", &head.candidate_oid], ""),
        "a\nb\nc"
    );
    assert_eq!(
        git(dir, &["ls-tree", "--name-only", &tail.candidate_oid], ""),
        "a\nb\nc\nd\ne\nf"
    );
    Ok(())
}
