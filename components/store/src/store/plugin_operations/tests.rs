use super::*;
use crate::plugin_operation::fixture;
use crate::store::observed_sql as sql;

mod limit;
mod random_journal;
mod resolution;

async fn advance_to_machine_commit(store: &Store, intent: &UninstallIntent) {
    for (from, to) in [
        (Phase::Prepared, Phase::StoppingSessions),
        (Phase::StoppingSessions, Phase::Uninstalling),
        (Phase::Uninstalling, Phase::MachineUninstalled),
    ] {
        store
            .advance_plugin_uninstall(&intent.operation_id, from, to, None)
            .await
            .unwrap();
    }
}

#[allow(clippy::too_many_lines)] // One atomicity, compensation-CAS and retained-reference story on both backends.
async fn contract(store: &Store) {
    store.migrate().await.unwrap();
    // Reader bridge accepts both retained schema-one and exact-incarnation
    // schema-two evidence on PostgreSQL and SQLite. No migration rewrite.
    let mut cas = fixture("installation-cas");
    cas.schema = 2;
    cas.installation_revision = Some(
        format!("installation-{}", "a".repeat(64))
            .try_into()
            .unwrap(),
    );
    store.begin_plugin_uninstall(&cas).await.unwrap();
    assert_eq!(
        store
            .plugin_uninstall_operation(&cas.operation_id)
            .await
            .unwrap()
            .unwrap()
            .intent,
        cas
    );
    let mut changed = cas.clone();
    changed.installation_revision = Some(
        format!("installation-{}", "b".repeat(64))
            .try_into()
            .unwrap(),
    );
    assert!(store.begin_plugin_uninstall(&changed).await.is_err());
    store
        .advance_plugin_uninstall(&cas.operation_id, Phase::Prepared, Phase::Aborted, None)
        .await
        .unwrap();
    let mut intent = fixture("atomic");
    intent.plugin_id = "codex".to_owned();
    intent.session_ids = vec!["sess-701".to_owned(), "sess-702".to_owned()];
    store
        .insert_session(&super::super::storage_contract_tests::session("sess-701"))
        .await
        .unwrap();
    store.begin_plugin_uninstall(&intent).await.unwrap();
    assert!(
        store.begin_plugin_uninstall(&intent).await.is_err(),
        "a repeated ID is evidence, not execution authority"
    );
    let mut conflict = intent.clone();
    conflict.actor = crate::plugin_operation::Actor::Admin {
        account: "another".to_owned(),
    };
    assert!(store.begin_plugin_uninstall(&conflict).await.is_err());
    conflict.operation_id = fixture("different").operation_id;
    assert!(
        store.begin_plugin_uninstall(&conflict).await.is_err(),
        "the open slot is unique"
    );
    assert!(store.commit_plugin_uninstall(&intent).await.is_err());
    advance_to_machine_commit(store, &intent).await;
    assert!(
        store.commit_plugin_uninstall(&intent).await.is_err(),
        "a missing session aborts the entire transaction"
    );
    assert_eq!(
        store.load_all().await.unwrap().len(),
        1,
        "an earlier UPDATE was rolled back"
    );
    assert_eq!(
        store
            .plugin_uninstall_operation(&intent.operation_id)
            .await
            .unwrap()
            .unwrap()
            .phase,
        Phase::MachineUninstalled
    );
    store
        .insert_session(&super::super::storage_contract_tests::session("sess-702"))
        .await
        .unwrap();
    let mut expanded = intent.clone();
    expanded.session_ids.pop();
    assert!(
        store.commit_plugin_uninstall(&expanded).await.is_err(),
        "intent digest prevents changing the deletion set"
    );
    store
        .update_status("sess-701", crate::agent_model::Status::Running)
        .await
        .unwrap();
    store.commit_plugin_uninstall(&intent).await.unwrap();
    assert!(store.load_all().await.unwrap().is_empty());
    let working = "SELECT COUNT(*) FROM sessions WHERE id = 'sess-701' AND status <> 'exited'";
    let working: i64 = sql::query_scalar(working)
        .fetch_one(&store.sqlite().pool)
        .await
        .unwrap();
    assert_eq!(working, 0, "a deleted session has ended");
    assert_eq!(
        store
            .plugin_uninstall_operation(&intent.operation_id)
            .await
            .unwrap()
            .unwrap()
            .phase,
        Phase::Completed
    );
    assert!(
        store
            .advance_plugin_uninstall(
                &intent.operation_id,
                Phase::MachineUninstalled,
                Phase::RestoringMachine,
                None
            )
            .await
            .is_err()
    );
    assert!(
        store
            .recover_plugin_uninstalls("service-test")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .plugin_uninstall_history("service-test", "hawk", "codex")
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(
        store
            .plugin_uninstall_history("other-service", "hawk", "codex")
            .await
            .unwrap()
            .is_empty()
    );
    store.begin_plugin_uninstall(&conflict).await.unwrap();
    // Retention must not erase the before-state references of an unfinished
    // operation, even after their original uninstall purge deadline.
    sql::query("UPDATE sessions SET purge_after_at_ms = 0 WHERE deleted_at_ms IS NOT NULL")
        .execute(&store.sqlite().pool)
        .await
        .unwrap();
    assert_eq!(store.purge_deleted(3).await.unwrap(), 0);
    let recovered = store
        .recover_plugin_uninstalls("service-test")
        .await
        .unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].phase, Phase::NeedsAttention);
    assert_eq!(recovered[0].attention_from, Some(Phase::Prepared));
    assert!(store.begin_plugin_uninstall(&conflict).await.is_err());
    assert!(
        store
            .recover_plugin_uninstalls("another-service")
            .await
            .is_err()
    );
    let again = store
        .recover_plugin_uninstalls("service-test")
        .await
        .unwrap();
    assert_eq!(again[0].attention_from, recovered[0].attention_from);
    assert_eq!(again[0].updated_at_ms, recovered[0].updated_at_ms);
    assert_eq!(
        store.purge_deleted(3).await.unwrap(),
        0,
        "recovery fencing also retains expired rows"
    );
}

#[tokio::test]
async fn sqlite_recovery_waits_for_writer_before_reading_journal() {
    contended_sqlite_recovery(true).await;
}

#[tokio::test]
async fn sqlite_empty_recovery_waits_for_writer() {
    contended_sqlite_recovery(false).await;
}

async fn contended_sqlite_recovery(pending: bool) {
    let root = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", root.path().join("journal.sqlite").display());
    let store = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let intent = fixture("contended-recovery");
    if pending {
        store.begin_plugin_uninstall(&intent).await.unwrap();
    }
    let db = store.sqlite();
    let mut writer = sql::begin(&db.pool).await.unwrap();
    sql::query("UPDATE plugin_uninstall_operations SET phase = 'stopping_sessions'")
        .execute(&mut *writer)
        .await
        .unwrap();

    // A deferred reader can see Prepared while this writer is uncommitted,
    // but cannot upgrade that snapshot to a writer, even with busy_timeout.
    let recovery = store.recover_plugin_uninstalls("service-test");
    tokio::pin!(recovery);
    let early = tokio::time::timeout(std::time::Duration::from_millis(100), &mut recovery).await;
    sql::commit(writer).await.unwrap();
    assert!(
        early.is_err(),
        "recovery must wait for the writer: {early:?}"
    );
    let operations = recovery.await.unwrap();
    if !pending {
        assert!(operations.is_empty());
        return;
    }
    assert_eq!(operations.len(), 1);
    assert_eq!(operations[0].phase, Phase::NeedsAttention);
    assert_eq!(operations[0].attention_from, Some(Phase::StoppingSessions));
    assert_eq!(operations[0].problem, Some(Problem::Interrupted));
    let again = store
        .recover_plugin_uninstalls("service-test")
        .await
        .unwrap();
    assert_eq!(again[0].attention_from, operations[0].attention_from);
    assert_eq!(again[0].updated_at_ms, operations[0].updated_at_ms);
}

#[tokio::test]
async fn sqlite_plugin_uninstall_transaction_contract() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    contract(&store).await;
    let db = store.sqlite();
    let synchronous: i64 = sql::query_scalar("PRAGMA synchronous")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        synchronous, 2,
        "intent must survive power loss before external effects"
    );
}

#[tokio::test]
async fn sqlite_reopen_preserves_every_interrupted_phase_without_replaying_it() {
    let root = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", root.path().join("journal.sqlite").display());
    let store = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let phases = [
        Phase::Prepared,
        Phase::StoppingSessions,
        Phase::Uninstalling,
        Phase::MachineUninstalled,
        Phase::RestoringMachine,
        Phase::RestoringSessions,
    ];
    for (index, phase) in phases.into_iter().enumerate() {
        let mut intent = fixture(&index.to_string());
        intent.plugin_id = format!("plugin-{index}");
        store.begin_plugin_uninstall(&intent).await.unwrap();
        let path = [
            Phase::Prepared,
            Phase::StoppingSessions,
            Phase::Uninstalling,
            Phase::MachineUninstalled,
            Phase::RestoringMachine,
            Phase::RestoringSessions,
        ];
        for pair in path.windows(2).take(index) {
            store
                .advance_plugin_uninstall(&intent.operation_id, pair[0], pair[1], None)
                .await
                .unwrap();
        }
        assert_eq!(
            store
                .plugin_uninstall_operation(&intent.operation_id)
                .await
                .unwrap()
                .unwrap()
                .phase,
            phase
        );
    }
    let db = store.sqlite();
    db.pool.close().await;
    drop(store);
    let reopened = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    reopened.migrate().await.unwrap();
    let recovered = reopened
        .recover_plugin_uninstalls("service-test")
        .await
        .unwrap();
    assert_eq!(recovered.len(), phases.len());
    for op in recovered {
        assert_eq!(op.phase, Phase::NeedsAttention);
        assert_eq!(op.problem, Some(Problem::Interrupted));
        assert!(phases.contains(&op.attention_from.unwrap()));
        assert!(
            reopened
                .advance_plugin_uninstall(
                    &op.intent.operation_id,
                    Phase::NeedsAttention,
                    Phase::Uninstalling,
                    None
                )
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn tampered_or_unknown_evidence_fails_closed_before_recovery() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let intent = fixture("tamper");
    store.begin_plugin_uninstall(&intent).await.unwrap();
    let db = store.sqlite();
    sql::query("UPDATE plugin_uninstall_operations SET intent = '{}' WHERE operation_id = ?1")
        .bind(&intent.operation_id)
        .execute(&db.pool)
        .await
        .unwrap();
    assert!(
        store
            .recover_plugin_uninstalls("service-test")
            .await
            .is_err()
    );
    let phase: String = sql::query_scalar("SELECT phase FROM plugin_uninstall_operations")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        phase, "prepared",
        "failed recovery must not discard original evidence"
    );
}

#[tokio::test]
async fn concurrent_slot_claims_accept_one_intent() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let first = fixture("first");
    let second = fixture("second");
    let (a, b) = tokio::join!(
        store.begin_plugin_uninstall(&first),
        store.begin_plugin_uninstall(&second)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(
        store
            .recover_plugin_uninstalls("service-test")
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn nonterminal_agent_advance_and_plugin_uninstall_exclude_each_other() {
    use crate::session_agent_key::SessionAgentKey;
    use crate::store::session_agents::advance::AgentRef;
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let meta = crate::store::fixtures::session("sess-advance-uninstall");
    store.insert_session(&meta).await.unwrap();
    let key = SessionAgentKey::new(&meta.id, 1);
    let from = AgentRef {
        agent_no: 1,
        provider: meta.provider.clone(),
        provider_account_id: meta.provider_account_id.as_str().into(),
    };
    let to = AgentRef {
        agent_no: 2,
        provider: "claude-code".into(),
        provider_account_id: "default".into(),
    };
    let mut intent = fixture("during-advance");
    intent.machine_id = meta.machine_id.clone();
    intent.plugin_id = to.provider.clone();
    intent.session_ids.clear();
    store
        .plan_agent_advance(&key, "op", &from, &to)
        .await
        .unwrap();
    assert!(
        store
            .begin_plugin_uninstall(&intent)
            .await
            .unwrap_err()
            .to_string()
            .contains("advance pending")
    );
    store
        .phase_agent_advance(&key, "op", "planned", "aborted", None)
        .await
        .unwrap();
    store.begin_plugin_uninstall(&intent).await.unwrap();
    assert!(
        store
            .plan_agent_advance(&key, "op2", &from, &to)
            .await
            .unwrap_err()
            .to_string()
            .contains("uninstall pending")
    );
}

/// The actor of a moved session would never hear of its deletion.
#[tokio::test]
async fn an_uninstall_leaves_the_sessions_of_an_actor_alone() {
    let root = tempfile::tempdir().unwrap();
    let artifacts = root.path().join("artifacts");
    let store = Store::connect("sqlite::memory:", artifacts).await.unwrap();
    store.migrate().await.unwrap();
    let meta = crate::store::fixtures::session("sess-moved");
    store.insert_session(&meta).await.unwrap();
    let mut intent = fixture("moved-session");
    intent.machine_id = meta.machine_id.clone();
    intent.plugin_id = meta.provider.clone();
    intent.session_ids = vec![meta.id.clone()];
    intent.active_session_ids.clear();
    intent.live_session_ids.clear();
    let mark = "INSERT INTO settings(key,value) VALUES('session_ledger:session:sess-moved',
        '{\"state\":\"moved\",\"generation\":1}')";
    let moved = async || {
        let moved = store.moved_sessions_of_plugin(&meta.machine_id, &meta.provider);
        moved.await.unwrap()
    };
    assert!(moved().await.is_empty());
    store.execute_for_test(mark).await.unwrap();
    assert_eq!(moved().await, ["sess-moved"]);
    let error = store.begin_checked_plugin_uninstall(&intent).await;
    let error = error.unwrap_err();
    assert!(error.is::<UninstallPreEffectRefusal>());
    assert_eq!(error.to_string(), SESSIONS_HAVE_MOVED);
    let begun = store.plugin_uninstall_operation(&intent.operation_id).await;
    assert!(begun.unwrap().is_none());

    // One that began before the mark deletes nothing of the session either.
    let back = "DELETE FROM settings WHERE key LIKE 'session_ledger:session:%'";
    store.execute_for_test(back).await.unwrap();
    store.begin_checked_plugin_uninstall(&intent).await.unwrap();
    let removed = "UPDATE plugin_uninstall_operations SET phase='machine_uninstalled'";
    store.execute_for_test(removed).await.unwrap();
    store.execute_for_test(mark).await.unwrap();
    assert!(store.commit_plugin_uninstall(&intent).await.is_err());
    let kept = store.load_restore_index().await.unwrap();
    assert!(kept.iter().any(|row| row.meta.id == meta.id));
    store.execute_for_test(back).await.unwrap();
    store.commit_plugin_uninstall(&intent).await.unwrap();
}

#[tokio::test]
async fn checked_uninstall_refuses_impact_approved_before_agent_advance() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let meta = crate::store::fixtures::session("sess-impact");
    store.insert_session(&meta).await.unwrap();
    let mut intent = fixture("stale-impact");
    intent.machine_id = meta.machine_id.clone();
    intent.plugin_id = meta.provider.clone();
    intent.session_ids = vec![meta.id.clone()];
    intent.active_session_ids.clear();
    intent.live_session_ids.clear();
    crate::store::fixtures::advance_agent(&store, &meta.id, 2, "claude-code", "default", None)
        .await;
    let error = store
        .begin_checked_plugin_uninstall(&intent)
        .await
        .unwrap_err();
    assert!(error.is::<UninstallPreEffectRefusal>());
    assert!(
        store
            .plugin_uninstall_operation(&intent.operation_id)
            .await
            .unwrap()
            .is_none()
    );
}
