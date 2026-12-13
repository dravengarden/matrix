use super::{integrator::*, *};
use sqlx::sqlite::SqlitePoolOptions;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn git(dir: &Path, args: &[&str], input: &str) -> String {
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "test@matrix.invalid")
        .env("GIT_COMMITTER_NAME", "Tester")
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
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

async fn setup<'a>(dir: &'a Path, branch: &'a str) -> (ChangeStore, Integrator<'a>, String) {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let store = ChangeStore::init_schema(&pool).await.unwrap();
    git(dir, &["init", "--bare", "-b", branch], "");
    let empty = git(dir, &["mktree"], "");
    let base = git(dir, &["commit-tree", &empty, "-m", "base"], "");
    git(dir, &["update-ref", "HEAD", &base], "");
    (
        store,
        Integrator {
            git_dir: dir,
            repo: "project",
            target_branch: branch,
            authority_epoch: 7,
        },
        base,
    )
}

fn change(writer: &Integrator<'_>, id: &str, path: &str, risk_tier: RiskTier) -> ChangeRecord {
    let dir = writer.git_dir;
    let blob = git(dir, &["hash-object", "-w", "--stdin"], id);
    let tree = git(dir, &["mktree"], &format!("100644 blob {blob}\t{path}\n"));
    let oid = git(dir, &["commit-tree", &tree, "-p", "HEAD", "-m", id], "");
    git(
        dir,
        &["update-ref", &format!("refs/changes/{id}/1"), &oid],
        "",
    );
    ChangeRecord {
        change_id: id.into(),
        repo: writer.repo.into(),
        target_branch: writer.target_branch.into(),
        intent: id.into(),
        current_revision: 1,
        revision_oid: oid,
        depends_on: vec![],
        vasco_spec: None,
        risk_tier,
        approved: false,
        state: ChangeState::Submitted,
        owner_session_id: None,
    }
}

async fn queue(store: &ChangeStore, w: &Integrator<'_>) -> Vec<ChangeRecord> {
    store
        .list_eligible_queue(w.repo, w.target_branch)
        .await
        .unwrap()
}

#[tokio::test]
async fn routine_batches_advance_both_default_branches_while_risky_changes_wait() {
    for branch in ["main", "columbus"] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (store, w, base) = setup(dir, branch).await;
        for (id, tier) in [
            ("high", RiskTier::High),
            ("one", RiskTier::Routine),
            ("critical", RiskTier::Critical),
            ("two", RiskTier::Routine),
        ] {
            store
                .submit_change(&change(&w, id, id, tier))
                .await
                .unwrap();
        }
        let batch = queue(&store, &w).await;
        assert_eq!(batch.len(), 2);
        let c = w.build_candidate(&batch).unwrap();
        assert_eq!(c.base_oid(), base);
        assert_eq!(git(dir, &["rev-parse", "HEAD"], ""), base);
        assert_eq!(
            git(dir, &["ls-tree", "--name-only", c.tree_oid()], ""),
            "one\ntwo"
        );
        store.record_candidate(&c).await.unwrap();
        store.advance_verified(&w, &c).await.unwrap();
        assert_eq!(git(dir, &["rev-parse", "HEAD"], ""), c.commit_oid());
        for id in ["high", "critical"] {
            assert_eq!(
                store.get_change(id).await.unwrap().state,
                ChangeState::Holding
            );
        }
        store.mark_approved("high", 1).await.unwrap();
        let approved = queue(&store, &w).await;
        assert_eq!(approved.len(), 1);
        assert_eq!(approved[0].change_id, "high");
        let stale = w.build_candidate(&approved).unwrap();
        store.record_candidate(&stale).await.unwrap();
        let revision = RevisionRecord {
            change_id: "high".into(),
            revision: 2,
            oid: batch[0].revision_oid.clone(),
            ref_name: "refs/changes/high/2".into(),
            patch_id: "patch".into(),
            created_at_ms: 1,
        };
        store.submit_revision(&revision).await.unwrap();
        assert!(store.submit_revision(&revision).await.is_err());
        assert!(store.mark_approved("high", 1).await.is_err());
        assert!(queue(&store, &w).await.is_empty());
        assert!(store.advance_verified(&w, &stale).await.is_err());
        assert_eq!(git(dir, &["rev-parse", "HEAD"], ""), c.commit_oid());
    }
}

#[tokio::test]
async fn delegate_bundle_is_ordered_and_indivisible() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, w, _) = setup(tmp.path(), "main").await;
    let mut a = change(&w, "a", "a", RiskTier::Routine);
    let mut b = change(&w, "b", "b", RiskTier::High);
    b.depends_on.push("a".into());
    let bundle = AtomicBundle {
        bundle_id: "pair".into(),
        planner_session_id: "planner".into(),
        repo: w.repo.into(),
        target_branch: "main".into(),
        change_ids: vec!["b".into(), "a".into()],
    };
    for c in [&b, &a] {
        store.submit_change(c).await.unwrap();
    }
    assert_eq!(store.submit_bundle(&bundle).await.unwrap(), ["a", "b"]);
    assert!(queue(&store, &w).await.is_empty());
    store.mark_approved("b", 1).await.unwrap();
    let batch = queue(&store, &w).await;
    assert_eq!(batch[0].change_id, "a");
    let partial = w.build_candidate(&batch[..1]).unwrap();
    store.record_candidate(&partial).await.unwrap();
    assert!(store.advance_verified(&w, &partial).await.is_err());
    let full = w.build_candidate(&batch).unwrap();
    store.record_candidate(&full).await.unwrap();
    store.advance_verified(&w, &full).await.unwrap();
    a.depends_on.push("b".into());
    assert_eq!(
        validate_and_order_bundle(&bundle, &[a.clone(), b.clone()]),
        Err(BundleError::Cycle)
    );
    a.depends_on = vec!["x".into()];
    assert_eq!(
        validate_and_order_bundle(&bundle, &[a.clone(), b.clone()]),
        Err(BundleError::MissingDependency("x".into()))
    );
    a.repo = "other".into();
    assert_eq!(
        validate_and_order_bundle(&bundle, &[a, b]),
        Err(BundleError::RepositoryMismatch("a".into()))
    );
}

#[tokio::test]
async fn conflict_names_offender_and_preserves_refs() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (store, w, _) = setup(dir, "main").await;
    for id in ["first", "second"] {
        store
            .submit_change(&change(&w, id, "shared file", RiskTier::Routine))
            .await
            .unwrap();
    }
    let refs = git(dir, &["show-ref"], "");
    let error = w.build_candidate(&queue(&store, &w).await).unwrap_err();
    assert_eq!(
        error.downcast::<ConflictReport>().unwrap(),
        ConflictReport {
            offending_change_id: "second".into(),
            conflicting_paths: vec!["shared file".into()]
        }
    );
    assert_eq!(git(dir, &["show-ref"], ""), refs);
}

#[tokio::test]
async fn concurrent_branch_move_rolls_back_registry() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (store, mut w, _) = setup(dir, "columbus").await;
    let a = change(&w, "a", "a", RiskTier::Routine);
    store.submit_change(&a).await.unwrap();
    let c = w.build_candidate(&queue(&store, &w).await).unwrap();
    store.record_candidate(&c).await.unwrap();
    w.authority_epoch += 1;
    assert!(store.advance_verified(&w, &c).await.is_err());
    w.authority_epoch -= 1;
    git(dir, &["update-ref", "HEAD", &a.revision_oid], "");
    let err = store.advance_verified(&w, &c).await.unwrap_err();
    assert!(err.to_string().contains("compare-and-swap"));
    assert_eq!(git(dir, &["rev-parse", "HEAD"], ""), a.revision_oid);
    assert_eq!(queue(&store, &w).await.len(), 1);
}

#[test]
fn bounded_diagnostics_identify_each_single_culprit() {
    for bad in 0..4 {
        let mut outcomes = vec![];
        while let BisectPlan::TestPrefix(n) = plan_bisect_splits(4, &outcomes) {
            outcomes.push(n <= bad);
            assert!(outcomes.len() <= 3);
        }
        assert_eq!(plan_bisect_splits(4, &outcomes), BisectPlan::Suspect(bad));
    }
    assert_eq!(plan_bisect_splits(32, &[false; 3]), BisectPlan::Escalate);
}

#[tokio::test]
async fn immutable_release_identity_distinguishes_variants_of_one_commit() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, w, commit_oid) = setup(tmp.path(), "main").await;
    let mut release = ReleaseManifest {
        release_id: "reader".into(),
        repo: w.repo.into(),
        commit_oid,
        authority_epoch: w.authority_epoch,
        lane: "machine".into(),
        variant: "reader".into(),
        platform: "x86_64-linux".into(),
        store_path: "/nix/store/reader".into(),
        nar_hash: "reader-hash".into(),
        capabilities: serde_json::json!({"writerSchema": 0}),
        worker_generation: Some("g1".into()),
        ordering_barrier: None,
        gate_evidence_hash: "evidence".into(),
        builder_id: "builder".into(),
        builder_signature: "reader-signature".into(),
        risk_tier: RiskTier::Routine,
        cardea_approval_id: None,
    };
    store.record_release(&release).await.unwrap();
    release.variant = "writer".into();
    release.store_path = "/nix/store/writer".into();
    release.nar_hash = "writer-hash".into();
    release.capabilities = serde_json::json!({"writerSchema": 1});
    release.ordering_barrier = Some(OrderingBarrier("schema-1".into()));
    release.builder_signature = "writer-signature".into();
    assert!(store.record_release(&release).await.is_err());
    release.release_id = "writer".into();
    store.record_release(&release).await.unwrap();
}
