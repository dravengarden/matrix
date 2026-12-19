use super::*;
use matrix_wire::execution_environment::{
    COLOCATED_PENDING_PHASE, ColocatedWorkspaceMode, EXECUTION_BINDING_SCHEMA, WorkspaceLocation,
};
use serde_json::{Value, json};

fn intent(session_id: &str) -> ColocatedPendingV1 {
    ColocatedPendingV1 {
        schema: EXECUTION_BINDING_SCHEMA,
        phase: COLOCATED_PENDING_PHASE.into(),
        preparation_id: uuid::Uuid::new_v4().to_string(),
        session_id: session_id.into(),
        machine_id: "hawk".into(),
        workspace_id: "repo".into(),
        source_path: "/src/repo".into(),
        account_id: uuid::Uuid::new_v4().to_string().try_into().unwrap(),
        base_session_id: None,
        include_uncommitted: None,
    }
}

fn fixture_generation() -> ColocatedGeneration {
    ColocatedGeneration {
        auth_generation: 2,
        provider_generation_digest: format!("sha256:{}", "a".repeat(64)),
    }
}

fn workspace(pending: &ColocatedPendingV1, cwd: &str) -> WorkspaceLocation {
    WorkspaceLocation {
        id: pending.workspace_id.clone(),
        worktree_id: pending.session_id.clone(),
        source_path: pending.source_path.clone(),
        cwd: cwd.into(),
    }
}

async fn seed(
    store: &Store,
    pending: &ColocatedPendingV1,
    cwd: &str,
    record: Option<Value>,
) -> super::super::SessionMeta {
    let generation = fixture_generation();
    let mut meta = json!({
        "id": pending.session_id, "provider": "antigravity", "machine_id": pending.machine_id,
        "workspace_id": pending.workspace_id, "workspace_source_path": pending.source_path,
        "provider_account_id": pending.account_id, "provider_auth_generation": generation.auth_generation,
        "provider_generation_digest": generation.provider_generation_digest, "cwd": cwd,
        "title": format!("antigravity · {cwd}"), "origin": "web", "status": "exited"
    });
    if let Some(record) = record {
        meta["execution_binding"] = record;
    }
    let meta = serde_json::from_value(meta).unwrap();
    store.insert_session(&meta).await.unwrap();
    meta
}

async fn durable_cas(url: &str) {
    let generation = fixture_generation();
    let root = tempfile::tempdir().unwrap();
    let artifacts = root.path().join("artifacts");
    let store = Store::connect(url, artifacts.clone()).await.unwrap();
    store.migrate().await.unwrap();
    let mut pending = intent("colocated");
    pending.base_session_id = Some("source".into());
    pending.include_uncommitted = Some(false);
    // Deliberately reorder the phase field to exercise SQLite's text representation.
    let mut record = serde_json::to_value(&pending).unwrap();
    let phase = record.as_object_mut().unwrap().remove("phase").unwrap();
    record["phase"] = phase;
    let mut meta = seed(&store, &pending, &pending.source_path, Some(record)).await;
    meta.status = crate::agent_model::Status::Starting;
    assert!(!meta.awaits_workspace_preparation());
    assert_eq!(
        meta.require_colocated_admission().unwrap_err(),
        "colocated_admission_unavailable",
    );

    // Restore a pending intent before any Machine result arrives.
    drop(store);
    let store = Store::connect(url, artifacts.clone()).await.unwrap();
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, None)
            .await
            .unwrap(),
        ColocatedPreparation::Pending(generation.clone())
    );
    assert_fork_intent_fenced(&store, &pending).await;
    let ready = pending
        .finalize(
            workspace(&pending, "/worktrees/session"),
            "incarnation".into(),
        )
        .unwrap();
    let mut stale = pending.clone();
    stale.preparation_id = "older".into();
    let stale_ready = stale
        .finalize(
            workspace(&stale, "/worktrees/old"),
            "old-incarnation".into(),
        )
        .unwrap();
    assert_eq!(
        store
            .prepare_colocated_binding(&stale, Some((&stale_ready, &generation)))
            .await
            .unwrap(),
        ColocatedPreparation::Conflict
    );
    // Lose the caller's response after the write. The next read recovers the
    // stored result without supplying another Machine response.
    drop(
        store
            .prepare_colocated_binding(&pending, Some((&ready, &generation)))
            .await
            .unwrap(),
    );
    drop(store);
    let store = Store::connect(url, artifacts).await.unwrap();
    let finalized = ColocatedPreparation::Finalized(Box::new(ready.clone()));
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, None)
            .await
            .unwrap(),
        finalized
    );
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, Some((&ready, &generation)))
            .await
            .unwrap(),
        finalized
    );
    let other = pending
        .finalize(workspace(&pending, "/worktrees/other"), "other".into())
        .unwrap();
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, Some((&other, &generation)))
            .await
            .unwrap(),
        ColocatedPreparation::Superseded(Box::new(ready.clone()))
    );
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, None)
            .await
            .unwrap(),
        finalized
    );
    assert_restore_preserves_binding(&store, &pending, finalized).await;
}

async fn assert_fork_intent_fenced(store: &Store, pending: &ColocatedPendingV1) {
    // The fork plan is part of the durable intent, not mutable retry input.
    let mut changed = pending.clone();
    changed.base_session_id = Some("other-source".into());
    assert_eq!(
        store
            .prepare_colocated_binding(&changed, None)
            .await
            .unwrap(),
        ColocatedPreparation::Conflict
    );
    changed.base_session_id.clone_from(&pending.base_session_id);
    changed.include_uncommitted = None;
    assert_eq!(
        store
            .prepare_colocated_binding(&changed, None)
            .await
            .unwrap(),
        ColocatedPreparation::Conflict
    );
}

async fn assert_restore_preserves_binding(
    store: &Store,
    pending: &ColocatedPendingV1,
    finalized: ColocatedPreparation,
) {
    assert!(
        store
            .trash_idle_sessions(std::slice::from_ref(&pending.session_id), &[], &[], 100)
            .await
            .unwrap()
    );
    assert_eq!(
        store
            .prepare_colocated_binding(pending, None)
            .await
            .unwrap(),
        ColocatedPreparation::Trashed
    );
    store
        .set_sessions_trashed(std::slice::from_ref(&pending.session_id), None)
        .await
        .unwrap();
    assert_eq!(
        store
            .prepare_colocated_binding(pending, None)
            .await
            .unwrap(),
        finalized
    );
}

async fn concurrent_cas_keeps_first_result(url: &str) {
    let generation = fixture_generation();
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let pending = intent("colocated-race");
    seed(
        &store,
        &pending,
        &pending.source_path,
        Some(serde_json::to_value(&pending).unwrap()),
    )
    .await;
    let a = pending
        .finalize(workspace(&pending, "/worktrees/a"), "incarnation-a".into())
        .unwrap();
    let b = pending
        .finalize(workspace(&pending, "/worktrees/b"), "incarnation-b".into())
        .unwrap();
    let (first, second) = tokio::join!(
        store.prepare_colocated_binding(&pending, Some((&a, &generation))),
        store.prepare_colocated_binding(&pending, Some((&b, &generation)))
    );
    let winner = match (first.unwrap(), second.unwrap()) {
        (ColocatedPreparation::Finalized(winner), ColocatedPreparation::Superseded(stored)) => {
            assert_eq!(winner.as_ref(), &a);
            assert_eq!(winner, stored);
            winner
        }
        (ColocatedPreparation::Superseded(stored), ColocatedPreparation::Finalized(winner)) => {
            assert_eq!(winner.as_ref(), &b);
            assert_eq!(winner, stored);
            winner
        }
        other => panic!("expected one binding to win the race: {other:?}"),
    };
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, None)
            .await
            .unwrap(),
        ColocatedPreparation::Finalized(winner)
    );
}

async fn cas_refuses_unprepared_rows(url: &str) {
    let generation = fixture_generation();
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    for (id, expects_binding, json_null) in [
        ("sql-null", false, false),
        ("json-null", false, true),
        ("wrong-cwd", true, false),
    ] {
        let pending = intent(id);
        let (cwd, record) = if expects_binding {
            ("/different", Some(serde_json::to_value(&pending).unwrap()))
        } else {
            (
                pending.source_path.as_str(),
                json_null.then_some(Value::Null),
            )
        };
        seed(&store, &pending, cwd, record).await;
        let ready = pending
            .finalize(
                workspace(&pending, "/worktrees/session"),
                "incarnation".into(),
            )
            .unwrap();
        assert_eq!(
            store
                .prepare_colocated_binding(&pending, Some((&ready, &generation)))
                .await
                .unwrap(),
            ColocatedPreparation::Conflict
        );
    }
    for delete in [false, true] {
        let pending = intent(if delete { "deleted" } else { "trashed" });
        seed(
            &store,
            &pending,
            &pending.source_path,
            Some(serde_json::to_value(&pending).unwrap()),
        )
        .await;
        if delete {
            store.delete_session(&pending.session_id).await.unwrap();
        } else {
            assert!(
                store
                    .trash_idle_sessions(std::slice::from_ref(&pending.session_id), &[], &[], 100)
                    .await
                    .unwrap()
            );
        }
        let ready = pending
            .finalize(
                workspace(&pending, "/worktrees/session"),
                "incarnation".into(),
            )
            .unwrap();
        assert_eq!(
            store
                .prepare_colocated_binding(&pending, Some((&ready, &generation)))
                .await
                .unwrap(),
            if delete {
                ColocatedPreparation::Gone
            } else {
                ColocatedPreparation::Trashed
            }
        );
    }
}

async fn reload_and_replay_keep_colocated_identity(url: &str) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let pending = intent("colocated-reload");
    let original = seed(
        &store,
        &pending,
        &pending.source_path,
        Some(serde_json::to_value(&pending).unwrap()),
    )
    .await;
    let ready = pending
        .finalize(
            workspace(&pending, "/worktrees/reload"),
            "incarnation".into(),
        )
        .unwrap();
    let initial = fixture_generation();
    let mut reloaded = original.clone();
    reloaded.provider_version = "0.2.68".into();
    reloaded.provider_generation_digest = format!("sha256:{}", "b".repeat(64));
    store.reload_provider(&reloaded).await.unwrap();
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, Some((&ready, &initial)))
            .await
            .unwrap(),
        ColocatedPreparation::GenerationChanged,
    );
    let ColocatedPreparation::Pending(latest) = store
        .prepare_colocated_binding(&pending, None)
        .await
        .unwrap()
    else {
        panic!("the same intent must remain pending after reload");
    };
    assert_eq!(
        latest.provider_generation_digest,
        reloaded.provider_generation_digest
    );
    let finalized = ColocatedPreparation::Finalized(Box::new(ready.clone()));
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, Some((&ready, &latest)))
            .await
            .unwrap(),
        finalized
    );

    reloaded.provider_version = "0.2.69".into();
    reloaded.provider_generation_digest = format!("sha256:{}", "c".repeat(64));
    store.reload_provider(&reloaded).await.unwrap();
    store.insert_session(&original).await.unwrap();
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, None)
            .await
            .unwrap(),
        finalized
    );
    let mut other_intent = pending.clone();
    other_intent.preparation_id = "different-intent".into();
    let mut other_creation = original;
    other_creation.execution_binding = Some(ExecutionBinding::from_record(
        serde_json::to_value(other_intent).unwrap(),
    ));
    assert!(store.insert_session(&other_creation).await.is_err());
}

async fn assert_in_place_candidate_refusals(
    store: &Store,
    ready: &ColocatedBindingV1,
    generation: &ColocatedGeneration,
) {
    let pending = &ready.pending;
    let mut wrong_mode = ready.clone();
    wrong_mode.mode = ColocatedWorkspaceMode::Worktree;
    assert!(
        store
            .prepare_colocated_binding(pending, Some((&wrong_mode, generation)))
            .await
            .is_err()
    );
    let mut wrong_workspace = ready.clone();
    wrong_workspace.workspace.worktree_id = "other".into();
    assert!(
        store
            .prepare_colocated_binding(pending, Some((&wrong_workspace, generation)))
            .await
            .is_err()
    );
    let mut forked = ready.clone();
    forked.pending.base_session_id = Some("parent".into());
    assert!(
        store
            .prepare_colocated_binding(pending, Some((&forked, generation)))
            .await
            .is_err()
    );
    let mut stale = ready.clone();
    stale.pending.preparation_id = "earlier".into();
    assert_eq!(
        store
            .prepare_colocated_binding(&stale.pending, Some((&stale, generation)))
            .await
            .unwrap(),
        ColocatedPreparation::Conflict
    );
    let mut stale_generation = generation.clone();
    stale_generation.auth_generation -= 1;
    assert_eq!(
        store
            .prepare_colocated_binding(pending, Some((ready, &stale_generation)))
            .await
            .unwrap(),
        ColocatedPreparation::GenerationChanged,
    );
    assert_eq!(
        store
            .inspect_colocated_preparation(pending)
            .await
            .unwrap()
            .0,
        ColocatedPreparation::Pending(generation.clone())
    );
}

async fn in_place_cas(url: &str) {
    let root = tempfile::tempdir().unwrap();
    let artifacts = root.path().join("artifacts");
    let store = Store::connect(url, artifacts.clone()).await.unwrap();
    store.migrate().await.unwrap();
    let pending = intent("colocated-in-place");
    let original = seed(&store, &pending, &pending.source_path, Some(json!(pending))).await;
    assert!(original.require_colocated_admission().is_err());
    let (ColocatedPreparation::Pending(generation), _) =
        store.inspect_colocated_preparation(&pending).await.unwrap()
    else {
        panic!("expected pending intention");
    };
    let ready = pending
        .finalize_with_mode(
            workspace(&pending, &pending.source_path),
            "0123456789abcdef0123456789abcdef".into(),
            ColocatedWorkspaceMode::InPlaceNonGit,
        )
        .unwrap();
    assert!(!ready.workspace.is_isolated_for(&pending.session_id));
    assert_in_place_candidate_refusals(&store, &ready, &generation).await;

    // Identical concurrent preparation results agree even though cwd does not
    // change. The execution binding, not cwd alone, is the durable decision.
    let (first, replay) = tokio::join!(
        store.prepare_colocated_binding(&pending, Some((&ready, &generation))),
        store.prepare_colocated_binding(&pending, Some((&ready, &generation)))
    );
    let finalized = ColocatedPreparation::Finalized(Box::new(ready.clone()));
    assert_eq!(first.unwrap(), finalized);
    assert_eq!(replay.unwrap(), finalized);
    drop(store);

    let store = Store::connect(url, artifacts).await.unwrap();
    assert_eq!(
        store
            .inspect_colocated_preparation(&pending)
            .await
            .unwrap()
            .0,
        finalized
    );
    let loaded = store
        .load_all()
        .await
        .unwrap()
        .into_iter()
        .find(|session| session.meta.id == pending.session_id)
        .unwrap()
        .meta;
    assert_eq!(loaded.cwd, original.cwd);
    assert_eq!(loaded.title, original.title);
    assert_eq!(
        loaded.execution_binding.as_ref().unwrap().colocated(),
        Some(ready.clone())
    );
    loaded.require_colocated_admission().unwrap();
    assert!(
        !store
            .pending_colocated_sessions(Some("hawk"), None, 64)
            .await
            .unwrap()
            .contains(&pending.session_id)
    );
    let worktree = pending
        .finalize(workspace(&pending, "/worktrees/other"), "other".into())
        .unwrap();
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, Some((&worktree, &generation)))
            .await
            .unwrap(),
        ColocatedPreparation::Superseded(Box::new(ready.clone()))
    );
    assert_restore_preserves_binding(&store, &pending, finalized).await;
    store.delete_session(&pending.session_id).await.unwrap();
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, Some((&ready, &generation)))
            .await
            .unwrap(),
        ColocatedPreparation::Gone
    );
}

#[test]
fn colocated_records_are_never_runnable_or_managed() {
    let pending = intent("wire");
    for bad_path in [
        "/src/repo",
        "/src/repo/child",
        "/src",
        "/alias//repo",
        "/alias/../repo",
    ] {
        assert!(
            pending
                .finalize(workspace(&pending, bad_path), "incarnation".into())
                .is_err()
        );
    }
    let mut foreign = workspace(&pending, "/worktrees/session");
    foreign.worktree_id = "another-session".into();
    assert!(pending.finalize(foreign, "incarnation".into()).is_err());
    let ready = pending
        .finalize(
            workspace(&pending, "/worktrees/session"),
            "incarnation".into(),
        )
        .unwrap();
    let in_place = pending
        .finalize_with_mode(
            workspace(&pending, &pending.source_path),
            "incarnation".into(),
            ColocatedWorkspaceMode::InPlaceNonGit,
        )
        .unwrap();
    for mut json in [
        serde_json::to_value(&pending).unwrap(),
        serde_json::to_value(&ready).unwrap(),
        serde_json::to_value(&in_place).unwrap(),
    ] {
        let binding = ExecutionBinding::from_record(json.clone());
        assert!(binding.decode().is_err());
        assert!(binding.managed().is_none());
        assert!(binding.colocated_pending().is_some() || binding.colocated().is_some());
        json["managed"] = Value::Null;
        let binding = ExecutionBinding::from_record(json);
        assert!(binding.colocated_pending().is_none() && binding.colocated().is_none());
    }
}

#[tokio::test]
async fn sqlite_colocated_binding_cas() {
    let root = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", root.path().join("store.db").display());
    durable_cas(&url).await;
    cas_refuses_unprepared_rows(&url).await;
    concurrent_cas_keeps_first_result(&url).await;
    reload_and_replay_keep_colocated_identity(&url).await;
    recovery_failure_is_fenced_by_the_durable_intent(&url).await;
    in_place_cas(&url).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres"]
async fn postgres_colocated_binding_cas() {
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap();
    durable_cas(&url).await;
    cas_refuses_unprepared_rows(&url).await;
    concurrent_cas_keeps_first_result(&url).await;
    reload_and_replay_keep_colocated_identity(&url).await;
    recovery_failure_is_fenced_by_the_durable_intent(&url).await;
    in_place_cas(&url).await;
}

async fn recovery_failure_is_fenced_by_the_durable_intent(url: &str) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::connect(url, temp.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let pending = intent("zz-colocated-failure");
    seed(&store, &pending, &pending.source_path, Some(json!(pending))).await;

    let scan = || store.pending_colocated_sessions(Some("hawk"), Some("zz-colocated-failur"), 1);
    assert_eq!(
        scan().await.unwrap(),
        std::slice::from_ref(&pending.session_id)
    );
    let (_, request_id) = store.inspect_colocated_preparation(&pending).await.unwrap();
    store.clear_colocated_failure(&pending).await.unwrap();
    assert_eq!(
        store
            .inspect_colocated_preparation(&pending)
            .await
            .unwrap()
            .1,
        request_id
    );
    let mut stale = pending.clone();
    stale.preparation_id = "old".into();
    store
        .set_colocated_failure(&stale, &request_id, FailureCode::IoError)
        .await
        .unwrap();
    assert_eq!(
        scan().await.unwrap(),
        std::slice::from_ref(&pending.session_id)
    );
    store
        .set_colocated_failure(&pending, &request_id, FailureCode::IoError)
        .await
        .unwrap();
    assert!(scan().await.unwrap().is_empty());
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, None)
            .await
            .unwrap(),
        ColocatedPreparation::Failed,
    );
    store.clear_colocated_failure(&pending).await.unwrap();
    assert_eq!(
        scan().await.unwrap(),
        std::slice::from_ref(&pending.session_id)
    );

    store
        .set_colocated_failure(&pending, &request_id, FailureCode::IoError)
        .await
        .unwrap();
    let (current, next_id) = store.inspect_colocated_preparation(&pending).await.unwrap();
    assert!(matches!(current, ColocatedPreparation::Pending(_)));
    assert_ne!(next_id, request_id);
    let request_id = next_id;
    let ready = pending
        .finalize(
            workspace(&pending, "/worktrees/colocated-failure"),
            "first".into(),
        )
        .unwrap();
    let generation = fixture_generation();
    let (failure, commit) = tokio::join!(
        store.set_colocated_failure(&pending, &request_id, FailureCode::IoError),
        store.prepare_colocated_binding(&pending, Some((&ready, &generation))),
    );
    failure.unwrap();
    assert_eq!(
        commit.unwrap(),
        ColocatedPreparation::Finalized(Box::new(ready.clone()))
    );
    assert_eq!(
        store
            .prepare_colocated_binding(&pending, None)
            .await
            .unwrap(),
        ColocatedPreparation::Finalized(Box::new(ready))
    );
    assert!(scan().await.unwrap().is_empty());
}
