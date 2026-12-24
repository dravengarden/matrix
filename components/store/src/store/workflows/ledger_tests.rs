//! What the import takes from the main Store, and what it refuses.
use super::{
    super::{
        rules::Gone,
        types::{
            AdmitWorkflowAgentOutcome, AdmitWorkflowOutcome, RecordWorkflowEvent,
            SettleWorkflowTerminal, WorkflowEventKind, WorkflowRpcKind, WorkflowState,
        },
    },
    *,
};
use crate::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup},
    store::fixtures::{session, workflow, workflow_agent},
};

struct Main {
    dir: tempfile::TempDir,
    store: Store,
}

impl Main {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.sqlite");
        let url = format!("sqlite://{}?mode=rwc", file.display());
        let store = Store::connect(&url, dir.path().join("artifacts"));
        let store = store.await.unwrap();
        store.migrate().await.unwrap();
        for id in ["a", "b"] {
            store.insert_session(&session(id)).await.unwrap();
        }
        Self { dir, store }
    }

    fn sql(&self, sql: &str) {
        let db = Connection::open(self.dir.path().join("main.sqlite")).unwrap();
        db.execute_batch(sql).unwrap();
    }

    /// One that runs, with an event and an agent that was prompted.
    async fn running(&self, id: &str, parent: &str, awaited: bool) {
        let mut new = workflow(id, parent, 5);
        if awaited {
            new.sync_wait_reserved = true;
            new.sync_wait_owner = Some("boot".into());
            new.sync_wait_lease_until_ms = Some(1_000);
        }
        let admitted = self.store.admit_workflow(new.clone()).await.unwrap();
        assert!(matches!(admitted, AdmitWorkflowOutcome::Admitted(_)));
        self.store
            .mark_workflow_running(id, &new.run_incarnation, 6)
            .await
            .unwrap()
            .unwrap();
        let event = RecordWorkflowEvent {
            workflow_id: id.into(),
            rpc_id: "say".into(),
            args_hash: "h".into(),
            kind: WorkflowEventKind::Phase,
            phase_name: Some("first".into()),
            body: "é".into(),
            now_ms: 7,
        };
        self.store.record_workflow_event(event).await.unwrap();
        self.store
            .check_or_reserve_workflow_rpc(id, "ask", WorkflowRpcKind::AgentRun, "h", 8)
            .await
            .unwrap();
        let agent = format!("agent-{id}");
        let added = self
            .store
            .admit_workflow_agent_run(workflow_agent(&agent, &new, "ask", 9))
            .await
            .unwrap();
        assert!(matches!(added, AdmitWorkflowAgentOutcome::Admitted(_)));
        let who = (agent.as_str(), format!("child-{agent}"));
        let who = (who.0, who.1.as_str());
        let sent = self
            .store
            .record_workflow_agent_dispatch(who, 1, "turn", None, Some(4), 10);
        assert!(sent.await.unwrap());
    }

    async fn end(&self, id: &str) {
        let end = SettleWorkflowTerminal {
            workflow_id: id.into(),
            terminal_state: WorkflowState::Completed,
            exit_code: Some(0),
            error_line: None,
            error_message: None,
            output_tail: "out".into(),
            output_total_bytes: 3,
            output_truncated: false,
            target_cleanup_confirmed: true,
            notice_text: "it is over".into(),
            current_boot_id: "boot".into(),
            suppress_notice: false,
            now_ms: 20,
        };
        self.store.settle_workflow_terminal(end).await.unwrap();
    }

    async fn rows(&self) -> Result<Vec<Whole>> {
        WorkflowTables::read_main(&self.store).await
    }
}

#[tokio::test]
async fn workflows_move_as_they_are() {
    let main = Main::new().await;
    // One is over, one runs after a clear of its session, and one was cleared.
    main.running("w1", "a", false).await;
    main.end("w1").await;
    let gone = Gone {
        runtime: true,
        target: true,
        session: true,
    };
    main.store
        .update_workflow_agent_cleanup_flags(
            "agent-w1",
            gone.runtime,
            gone.target,
            gone.session,
            None,
            21,
        )
        .await
        .unwrap();
    main.running("w2", "b", false).await;
    main.store
        .clear_conversation("b", 30, None, None, None)
        .await
        .unwrap();
    main.running("w3", "b", true).await;

    let rows = main.rows().await.unwrap();
    let seen: Vec<_> = rows
        .iter()
        .map(|Whole { entry, events }| {
            assert!(entry.asked, "nobody starts it again");
            assert_eq!((events.len(), entry.run.receipts.len()), (1, 2));
            let state = entry.run.record.state;
            let held = entry.run.record.is_held();
            (state, held, entry.told, entry.clear_generation)
        })
        .collect();
    assert_eq!(
        seen,
        [
            (WorkflowState::Completed, false, true, 0),
            (WorkflowState::Cancelling, true, false, 0),
            (WorkflowState::Running, true, false, 1),
        ]
    );

    let home = main.dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let mut writer = HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap();
    writer.install_core::<WorkflowTables>().unwrap();
    writer
        .core::<WorkflowTables, _>(|tx| WorkflowTables::write(tx, &rows, 40))
        .unwrap();
    let ledger = Ledger::start(writer);
    assert_eq!(ledger.read(WorkflowTables::read).unwrap(), rows);
}

/// Whoever waited for a result may still take it, or the row says something that
/// the actor has no place for. Then nothing moves.
#[tokio::test]
async fn what_does_not_fit_is_refused() {
    for (change, why) in [
        ("", "its caller may still take the result"),
        (
            "UPDATE workflow_agents SET parent_session_id='b'",
            "an agent of another session",
        ),
        ("UPDATE workflow_events SET seq=2", "event 1 is missing"),
        (
            "INSERT INTO workflow_notices(completion_id,workflow_id,parent_session_id,
                 clear_generation,state,notice_text,created_at_ms,updated_at_ms)
             VALUES ('workflow-notice:w','w','a',0,'enqueued','x',1,1)",
            "its session has a notice, but it is not over",
        ),
    ] {
        let main = Main::new().await;
        main.running("w", "a", true).await;
        main.running("v", "a", true).await;
        assert_eq!(main.rows().await.unwrap().len(), 2);
        if change.is_empty() {
            main.end("w").await;
            main.end("v").await;
        } else {
            main.sql(change);
        }
        let refused = format!("{:#}", main.rows().await.unwrap_err());
        assert!(
            refused.contains(&format!("the workflow w of session a: {why}")),
            "{refused}"
        );
        // Every one that keeps the others back is named.
        let both = !change.starts_with("INSERT");
        assert_eq!(refused.contains("the workflow v"), both, "{refused}");
        if change.is_empty() {
            for id in ["w", "v"] {
                let told = main.store.release_sync_wait_and_enqueue(id, "boot", 21);
                assert!(told.await.unwrap());
            }
            let rows = main.rows().await.unwrap();
            assert!(rows.iter().all(|whole| whole.entry.told));
        }
    }
}
