//! Every question gets the same answer before and after the move.
use std::path::Path;

use serde_json::{Value, json};

use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    managed_calls::lifecycle::State,
    store::{
        ApprovalScopeKind, NewApproval,
        background_commands::{
            AdmitBackgroundCommand, BackgroundCleanupState as Cleanup,
            BackgroundCommandState as Command, SettleBackgroundCommand,
        },
        fixtures::{managed_call, managed_call_in, session, workflow, workflow_agent},
        standalone_browsers::NewBrowser,
        workflows::types::{
            AdmitWorkflowAgentOutcome, RecordWorkflowEvent, WorkflowEventKind, WorkflowRpcKind,
        },
    },
};

const SESSIONS: [&str; 3] = ["a", "b", "nobody"];
const MACHINES: [&str; 3] = ["host-a", "host-b", "nowhere"];

/// An open watch.
const OPEN: &str = "
    INSERT INTO peer_watches(sender,target,prompt,owner,kind,started_at_ms,generation,
        sender_created_at_ms,target_created_at_ms)
    VALUES ('a','b','p','owner','submit',1,'last',1,1), ('b','a','q','other','submit',2,'last',1,1)";

async fn command(store: &Store, n: i64, session: &str, machine: &str) -> String {
    let id = format!("bg-{n}");
    let new = AdmitBackgroundCommand {
        command_id: id.clone(),
        session_id: session.into(),
        owner_user_id: "owner".into(),
        provider_account_id: String::new(),
        target_machine_id: machine.into(),
        operation_id: format!("o{n}"),
        args_hash: "h".into(),
        expected_clear_generation: None,
        command_preview: "é".into(),
        cwd: "/tmp".into(),
        deadline_ms: 100,
        now_ms: n / 2,
    };
    store.admit_background_command(new).await.unwrap();
    id
}

/// Calls that are over, run or wait, for each of the sessions.
async fn calls(store: &Store) {
    let steps = [State::Starting, State::Running, State::Completed];
    for n in 0..6 {
        let call = format!("c{n}");
        let child = format!("k{n}");
        let parent = SESSIONS[n % 2];
        let ids = [parent, call.as_str(), child.as_str(), call.as_str()];
        let at = i64::try_from(n).unwrap();
        let (mut now, request) = managed_call(ids, "look", n != 4, at);
        store.admit_managed_call(&now, &request).await.unwrap();
        for state in steps.into_iter().take(n) {
            let mut next = managed_call_in(&now, state, at + 1);
            if state == State::Completed {
                let image = json!([{"url": format!("/api/artifacts/{n}.png")}, {"url": 1}]);
                next.result.as_mut().unwrap()["artifacts"] = image;
            }
            assert!(store.advance_managed_call(&now, &next).await.unwrap());
            now = next;
        }
        if n > 3 {
            let done = store.dismiss_managed_call(parent, &call, n == 5).await;
            assert!(done.unwrap());
        }
    }
}

/// Commands, browsers and workflows in every state that the questions tell apart.
async fn fill(store: &Store, db: &rusqlite::Connection) {
    for id in SESSIONS.into_iter().take(2) {
        store.insert_session(&session(id)).await.unwrap();
    }
    calls(store).await;
    db.execute(OPEN, []).unwrap();
    for n in 0..8 {
        let at = usize::try_from(n % 2).unwrap();
        let id = command(store, n, SESSIONS[at], MACHINES[usize::from(n > 5)]).await;
        if n % 4 != 0 {
            let running = store.mark_background_command_running(&id, 9, 90, 10);
            assert!(running.await.unwrap());
        }
        if n < 6 {
            let cleanup = [Cleanup::Confirmed, Cleanup::Unconfirmed][usize::from(n % 3 == 0)];
            let end = SettleBackgroundCommand {
                command_id: id,
                state: [Command::Completed, Command::Failed][at],
                cleanup_state: cleanup,
                exit_code: Some(1),
                reason: Some("why".into()),
                output_preview: Some("out".into()),
                output_total_bytes: 3,
                output_truncated: false,
                finished_at_ms: 20 + n,
                now_ms: 20 + n,
                enqueue_notice: false,
                notice_text: None,
            };
            store.settle_background_command(end).await.unwrap();
        }
    }
    // One of them for a named account.
    let named = "UPDATE background_commands SET provider_account_id='acc' WHERE command_id='bg-3'";
    db.execute(named, []).unwrap();

    for n in 0..4 {
        let owner = ["owner", "other"][usize::from(n == 3)];
        let new = NewBrowser {
            browser_id: format!("brw-{n}"),
            label: format!("browser {n}"),
            machine_id: MACHINES[n % 2].into(),
            instance_id: "i".into(),
            start_url: None,
            folder_id: None,
            position: 1,
        };
        let operation = format!("create-{n}");
        let created = store.create_standalone_browser(owner, (&operation, "h"), &new, 5);
        created.await.unwrap();
    }
    let reset = store.begin_standalone_browser_reset("owner", "brw-1", ("r", 0));
    reset.await.unwrap().unwrap();
    let deleted = store.begin_standalone_browser_delete("other", ("d", "h"), ("brw-3", 1), 6);
    deleted.await.unwrap();

    for (at, id) in ["w0", "w1", "w2"].into_iter().enumerate() {
        let new = workflow(id, SESSIONS[at % 2], 5);
        store.admit_workflow(new.clone()).await.unwrap();
        let run = store.mark_workflow_running(id, &new.run_incarnation, 6);
        run.await.unwrap().unwrap();
        for number in 0..3 {
            let event = RecordWorkflowEvent {
                workflow_id: id.into(),
                rpc_id: format!("say-{number}"),
                args_hash: "h".into(),
                kind: WorkflowEventKind::Phase,
                phase_name: Some("first".into()),
                body: "é".into(),
                now_ms: 7,
            };
            store.record_workflow_event(event).await.unwrap();
        }
        // Eight of them are the limit of a Machine.
        for number in 0..[3, 3, 2][at] {
            let rpc = format!("ask-{number}");
            let reserved =
                store.check_or_reserve_workflow_rpc(id, &rpc, WorkflowRpcKind::AgentRun, "h", 8);
            reserved.await.unwrap();
            // Two at the same time, so that the ID decides about their order.
            let agent = format!("agent-{id}-{}", 2 - number);
            let new = workflow_agent(&agent, &new, &rpc, 9);
            let admitted = store.admit_workflow_agent_run(new).await.unwrap();
            assert!(matches!(admitted, AdmitWorkflowAgentOutcome::Admitted(_)));
            if number > 0 {
                let child = format!("child-{agent}");
                let who = (agent.as_str(), child.as_str());
                let sent = store.record_workflow_agent_dispatch(who, 1, "turn", None, Some(4), 10);
                assert!(sent.await.unwrap());
            }
        }
    }
    // The states that the agents and workflows can be in otherwise.
    db.execute_batch(
        "UPDATE workflow_agents SET state='waiting' WHERE agent_id='agent-w0-0';
         UPDATE workflow_agents SET state='failed' WHERE agent_id='agent-w0-1';
         UPDATE workflow_agents SET state='killed', cleanup_state='confirmed',
             runtime_cleanup_confirmed=1, target_cleanup_confirmed=1
             WHERE agent_id='agent-w1-0';
         UPDATE workflow_agents SET provider_account_id='acc' WHERE agent_id='agent-w1-1';
         UPDATE workflows SET provider_account_id='acc', updated_at_ms=1 WHERE workflow_id='w2';
         UPDATE workflows SET state='completed', cleanup_state='confirmed', finished_at_ms=30
             WHERE workflow_id='w1';",
    )
    .unwrap();
}

macro_rules! ask {
    ($all:ident, $($asked:expr),* $(,)?) => {
        $($all.push((
            stringify!($asked).split_whitespace().collect::<String>(),
            json!($asked.await.unwrap()),
        ));)*
    };
}

/// What holds the session. The view names a watch by its Controller too.
async fn work(store: &Store, session: &str) -> Value {
    let mut all = store.session_work(session).await.unwrap();
    for row in all.iter_mut().filter(|row| row.work_kind == "peer_watch") {
        let watch = row.work_id.trim_end_matches("|last").to_owned();
        row.work_id = watch;
    }
    json!(all.iter().map(|row| format!("{row:?}")).collect::<Vec<_>>())
}

async fn since(store: &Store, all: &mut Vec<(String, Value)>) {
    for since in 0..7 {
        let limit = 3;
        ask!(
            all,
            store.calls_missing_anchor(since, 2),
            store.session_is_called(&format!("k{since}"))
        );
        let completed = store.completed_calls(since, limit).await.unwrap();
        let completed = completed.into_iter();
        let completed =
            completed.map(|one| (one.admission_order, one.document, one.request_document));
        all.push(("completed".into(), json!(completed.collect::<Vec<_>>())));
        let ended = store.ended_calls(since, 6, limit).await.unwrap();
        let ended = ended
            .iter()
            .map(|one| (one.admission_order, json!(one.record().unwrap())));
        all.push(("ended".into(), json!(ended.collect::<Vec<_>>())));
        let told = store.reconcile_call_notice_echoes(since, 9).await.unwrap();
        all.push(("told".into(), json!([since, told.terminal_calls])));
    }
}

async fn of_workflows(store: &Store, all: &mut Vec<(String, Value)>) {
    for id in ["w0", "w1", "w2", "w9"] {
        let operation = workflow(id, "a", 5).operation_id;
        ask!(
            all,
            store.get_workflow("a", id),
            store.get_workflow("b", id),
            store.get_workflow_by_id(id),
            store.get_workflow_by_operation("a", &operation),
            store.list_workflow_events(id, 2),
            store.list_workflow_events(id, 100),
            store.list_workflow_agents(id),
        );
        for number in 0..3 {
            let (rpc, agent) = (format!("ask-{number}"), format!("agent-{id}-{number}"));
            let child = format!("child-{agent}");
            let created = format!("create-{agent}");
            ask!(
                all,
                store.workflow_rpc_receipt(id, &rpc),
                store.workflow_agent_by_create_rpc_id(id, &created),
                store.workflow_agent_by_id(&agent),
                store.workflow_agent_by_child_session(&child),
                store.session_is_workflow_agent(&child),
            );
        }
    }
}

/// All answers, each with its question.
async fn answers(store: &Store) -> Vec<(String, Value)> {
    let mut all = Vec::new();
    for session in SESSIONS {
        ask!(
            all,
            store.active_or_unconfirmed_background_commands_for_session(session),
            store.list_background_commands(session, None, 3),
            store.list_background_commands(session, None, 100),
            store.list_background_commands(session, Some(Command::Running), 100),
            store.list_background_commands(session, Some(Command::Completed), 1),
            store.list_workflows(session),
            store.card_call_index(session),
            store.cache_open_peer_watch(session, "owner"),
            store.cache_open_peer_watch(session, "other"),
            store.cache_open_notified_call(session),
        );
        let pinned = store
            .check_native_conversation_references("m", "codex", "acc", session, "native")
            .await;
        all.push(("work".into(), work(store, session).await));
        all.push(("pinned".into(), json!(format!("{:?}", pinned.unwrap()))));
        for n in 0..9 {
            let (id, operation) = (format!("bg-{n}"), format!("o{n}"));
            ask!(
                all,
                store.background_command(session, &id),
                store.background_command_by_id(&id),
                store.background_command_by_operation(session, &operation),
            );
        }
    }
    for machine in MACHINES {
        ask!(
            all,
            store.active_or_unconfirmed_background_commands_for_machine(machine),
            store.standalone_browsers_on_machine(machine),
        );
    }
    for account in ["", "acc", "none"] {
        ask!(
            all,
            store.active_or_unconfirmed_background_commands_for_account(account),
            store.active_or_unconfirmed_workflows_for_account(account),
            store.active_or_unconfirmed_workflow_agents_for_account(account),
        );
    }
    let sessions = store.active_or_unconfirmed_background_command_sessions();
    let mut sessions = sessions.await.unwrap();
    sessions.sort_unstable();
    all.push(("sessions".into(), json!(sessions)));
    for owner in ["owner", "other", "none"] {
        ask!(
            all,
            store.standalone_browsers(owner),
            store.standalone_browser(owner, "brw-1"),
            store.standalone_browser(owner, "brw-3"),
        );
    }
    since(store, &mut all).await;
    let mut pins: Vec<_> = store
        .load_restore_recovery_pins()
        .await
        .unwrap()
        .into_iter()
        .collect();
    pins.sort_unstable();
    all.push(("pins".into(), json!(pins)));
    for session in SESSIONS {
        let one = [session.to_owned()];
        let trash = store.trash_idle_sessions(&one, &[], &[], 9);
        assert!(!trash.await.unwrap(), "{session}");
    }
    // What keeps a session from its actor.
    for session in SESSIONS {
        let stored = store.stored_session(session).await.unwrap();
        let open = stored.map(|stored| format!("{:?}", stored.open));
        all.push(("stored_session".into(), json!(open)));
    }
    ask!(
        all,
        store.last_call_admission(),
        store.managed_call_admission_high_water(),
        store.active_task_session_ids(),
        store.retained_session_ids(),
        store.standalone_browsers_pending(),
        store.non_terminal_or_unconfirmed_workflows(),
        store.non_confirmed_workflow_agents(),
        store.running_workflow_agents_with_dispatch(),
        store.list_workflows_pending_target_purge(1),
        store.list_workflows_pending_target_purge(10),
    );
    of_workflows(store, &mut all).await;
    all
}

async fn open(dir: &Path) -> (Store, rusqlite::Connection) {
    std::fs::create_dir(dir.join("home")).unwrap();
    let file = dir.join("main.sqlite");
    let url = format!("sqlite://{}?mode=rwc", file.display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    (store, rusqlite::Connection::open(&file).unwrap())
}

/// The questions must not compare nothing with nothing.
fn not_empty(all: &[(String, Value)]) {
    let empty = |answer: &Value| {
        [json!(null), json!([]), json!({}), json!(false), json!(0)].contains(answer)
            || *answer == json!("None")
            || *answer == json!("Missing")
    };
    for question in all.iter().map(|(question, _)| question) {
        let mut same = all.iter().filter(|(other, _)| other == question);
        assert!(same.any(|(_, answer)| !empty(answer)), "{question}");
    }
}

async fn move_there(store: &Store, dir: &Path) -> Ledger {
    let home = dir.join("home");
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let writer = HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap();
    let ledger = Ledger::start(writer);
    let floor = dir.join("floor");
    let reads = format!(
        r#"{{"schema":1,"readerSchema":{}}}"#,
        ledger_format::WORKFLOWS
    );
    std::fs::write(&floor, reads).unwrap();
    let hold = store.hold_notices().unwrap();
    let moved = store.move_notices_for_test(&hold, &home, &ledger, &floor);
    moved.await.unwrap();
    ledger
}

#[tokio::test]
async fn every_question_has_the_same_answer_after_the_move() {
    let dir = tempfile::tempdir().unwrap();
    let (store, db) = open(dir.path()).await;
    fill(&store, &db).await;
    let before = answers(&store).await;
    not_empty(&before);
    let _ledger = move_there(&store, dir.path()).await;
    // The old rows say something else from now on.
    db.execute_batch(
        "DELETE FROM background_commands; DELETE FROM standalone_browsers;
         DELETE FROM workflow_agents; DELETE FROM workflow_events;
         DELETE FROM workflow_rpc_receipts; DELETE FROM workflows;
         DELETE FROM managed_review_sources; DELETE FROM managed_review_inputs;
         DELETE FROM managed_call_notices; DELETE FROM managed_agent_calls;
         DELETE FROM peer_watches;",
    )
    .unwrap();
    for ((question, before), (_, after)) in before.into_iter().zip(answers(&store).await) {
        assert_eq!(after, before, "{question}");
    }
    let mut images = store.moved_call_images().await.unwrap();
    images.sort_unstable();
    let expected = [3, 4, 5].map(|n| format!("/api/artifacts/{n}.png"));
    assert_eq!(images, expected);
    let home = store.stay::<WorkflowTables>().await.unwrap();
    for (account, holds) in [("acc", true), ("none", false)] {
        let read = move |db: &_| workflows::holds_account(db, account);
        let home = home.home().unwrap();
        assert_eq!(home.read::<WorkflowTables, _>(read).await.unwrap(), holds);
    }
    drop(home);
    // A change is refused. It does not look like one with nothing to do.
    let refused = store.mark_background_command_stopping("bg-7", 50).await;
    assert!(format!("{:#}", refused.unwrap_err()).contains("have moved"));
    let refused = store.mark_workflow_cancelling("w0", false, 50).await;
    assert!(format!("{:#}", refused.unwrap_err()).contains("have moved"));
    let refused = store.settle_standalone_browser_reset("owner", "brw-1", "r", None);
    assert!(format!("{:#}", refused.await.unwrap_err()).contains("have moved"));
}

/// The work of the ledger is read first. A move of work after that is noticed.
#[tokio::test]
async fn a_session_does_not_leave_while_its_work_moves() {
    let dir = tempfile::tempdir().unwrap();
    let (store, db) = open(dir.path()).await;
    store.insert_session(&session("a")).await.unwrap();
    let marks = store.stored_session("a").await.unwrap().unwrap();
    assert_eq!(marks.open, []);
    // As another process that has not located the ledger sees it.
    db.execute(
        "INSERT INTO agent_api_operations(owner_user_id,parent_session_id,operation_id,
             request_hash,created_at_ms) VALUES('matrix.moved','','tasks','moved',1)",
        [],
    )
    .unwrap();
    let refused = store.stored_session("a").await.unwrap_err();
    assert!(format!("{refused:#}").contains("meanwhile"), "{refused:#}");
}

/// Notices of every kind in every state, also those that stay in the main Store.
const NOTICES: &str = "
    INSERT INTO managed_call_notices VALUES
        ('call-notice:1','1','a','enqueued',7,'cmd','ep',NULL,NULL,'key',1,2),
        ('call-notice:2','2','a','accepted',7,'cmd','ep',6,NULL,NULL,1,2),
        ('call-notice:3','3','a','consumed',5,'cmd','ep',7,'turn_completed','key',1,9),
        ('call-notice:4','4','b','unknown',NULL,NULL,NULL,NULL,'echo_unreadable',NULL,2,3);
    INSERT INTO background_command_notices(completion_id,command_id,parent_session_id,
        clear_generation,state,reason,notice_text,created_at_ms,updated_at_ms)
    VALUES ('bg-command-notice:c','c','a',4,'enqueued',NULL,'done \"c\"',3,4),
        ('bg-command-notice:d','d','b',0,'consumed','result_read','é',3,4);
    INSERT INTO subagent_notices(completion_id,subagent_id,parent_session_id,turn_seq,
        clear_generation,state,reason,notice_text,created_at_ms,updated_at_ms)
    VALUES ('subagent-notice:s:1','s','a',1,0,'unknown','echo_unreadable','',3,4);
    INSERT INTO workflow_notices(completion_id,workflow_id,parent_session_id,
        clear_generation,state,reason,notice_text,created_at_ms,updated_at_ms)
    VALUES ('workflow-notice:w','w','a',0,'unknown','dispatch_unconfirmed','',3,4);
    INSERT INTO peer_notices(completion_id,parent_session_id,notice_kind,membership_available,
        member_keys_json,startup_failure_json,clear_generation,state,echo_seq,reason,
        notice_text,delivery_cmid,created_at_ms,updated_at_ms)
    VALUES
        ('session-notice:p','a','single',0,'[]',NULL,2,'unknown',8,'worker_stopped','x',
            'session-notice:p2',5,6),
        ('session-notice:wave:1','b','wave',1,'[\"k\"]','{\"f\":1}',0,'enqueued',NULL,NULL,
            'wave',NULL,5,6);
    INSERT INTO approval_notices(completion_id,approval_id,parent_session_id,outcome,
        clear_generation,state,notice_text,created_at_ms,updated_at_ms)
    VALUES ('approval-notice:apr-1:declined','apr-1','a','declined',0,'enqueued','no',1,1);";

const IDS: [&str; 13] = [
    "call-notice:1",
    "call-notice:2",
    "call-notice:3",
    "call-notice:4",
    "bg-command-notice:c",
    "bg-command-notice:d",
    "subagent-notice:s:1",
    "workflow-notice:w",
    "session-notice:p",
    "session-notice:p2",
    "session-notice:wave:1",
    "approval-notice:apr-1:declined",
    "something else",
];

/// One question to a person in each state, and those that still have to do something.
async fn approvals(store: &Store, db: &rusqlite::Connection) {
    for n in 0..8 {
        let new = NewApproval {
            approval_id: format!("apr-{n}"),
            parent_session_id: SESSIONS[n % 2].into(),
            request_id: format!("r{}", n / 2),
            scope_kind: ApprovalScopeKind::Policy,
            scope_value: "codex".into(),
            request_fingerprint: format!("f{n}"),
            agent: "codex".into(),
            purpose_json: "null".into(),
            summary: "\"pending\"".into(),
            reason: "policy".into(),
            preset: None,
            deferred_call_json: None,
            expires_at_ms: [10, 20][n / 4],
            now_ms: i64::try_from(n / 3).unwrap(),
        };
        store.record_pending_approval(&new).await.unwrap();
    }
    db.execute_batch(
        "UPDATE managed_call_approvals SET state='decided', decision='once'
             WHERE approval_id IN ('apr-1','apr-2','apr-3');
         UPDATE managed_call_approvals SET deferred_call_json='{}',
             deferred_dispatch_state='pending' WHERE approval_id='apr-2';
         UPDATE managed_call_approvals SET policy_apply_state='pending', decision='session'
             WHERE approval_id='apr-3';
         UPDATE managed_call_approvals SET state='admitted', decision='session',
             policy_apply_state='pending' WHERE approval_id='apr-4';
         UPDATE managed_call_approvals SET state='expired' WHERE approval_id='apr-5';",
    )
    .unwrap();
}

macro_rules! show {
    ($all:ident, $($asked:expr),* $(,)?) => {
        $($all.push((
            stringify!($asked).split_whitespace().collect::<String>(),
            json!(format!("{:?}", $asked.await.unwrap())),
        ));)*
    };
}

async fn answers_about_notices(store: &Store) -> Vec<(String, Value)> {
    let mut all = Vec::new();
    for session in SESSIONS {
        let calls: Vec<String> = (0..6).map(|n| n.to_string()).collect();
        ask!(
            all,
            store.call_notice_deliveries_for_parent(session, &calls),
            store.approval_prompt_revision(session),
        );
        for call in &calls {
            show!(all, store.call_notice_delivery(session, call));
        }
        for id in IDS {
            show!(
                all,
                store.call_notice_by_parent_completion_id(session, id),
                store.background_command_notice(session, id),
                store.workflow_notice(session, id),
                store.peer_notice(session, id),
                store.approval_notice(session, id),
            );
            ask!(all, store.notice_echo_unreadable(session, id));
        }
        all.push(("work".into(), work(store, session).await));
        for n in 0..8 {
            let (id, request) = (format!("apr-{n}"), format!("r{n}"));
            show!(all, store.managed_call_approval(session, &id));
            for at in [5, 15, 25] {
                let kind = ApprovalScopeKind::Policy;
                let print = format!("f{}", n * 2);
                show!(
                    all,
                    store.check_approval(session, &request, kind, "codex", &print, at),
                );
            }
        }
    }
    for at in [5, 10, 15, 25] {
        ask!(all, store.load_recoverable_approvals(at));
    }
    all
}

#[tokio::test]
async fn notices_and_approvals_have_the_same_answer_after_the_move() {
    let dir = tempfile::tempdir().unwrap();
    let (store, db) = open(dir.path()).await;
    for id in SESSIONS.into_iter().take(2) {
        store.insert_session(&session(id)).await.unwrap();
    }
    db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    db.execute_batch(NOTICES).unwrap();
    approvals(&store, &db).await;
    db.execute("UPDATE sessions SET deleted_at_ms=1 WHERE id='b'", [])
        .unwrap();
    let before = answers_about_notices(&store).await;
    not_empty(&before);

    let _ledger = move_there(&store, dir.path()).await;
    db.execute_batch(
        "DELETE FROM managed_call_notices; DELETE FROM background_command_notices;
         DELETE FROM workflow_notices; DELETE FROM peer_notices; DELETE FROM approval_notices;
         DELETE FROM managed_call_approvals; DELETE FROM managed_call_approval_revisions;",
    )
    .unwrap();
    let after = answers_about_notices(&store).await;
    for ((question, before), (_, after)) in before.into_iter().zip(after) {
        assert_eq!(after, before, "{question}");
    }

    // The old way settles none of them any more, and takes none for a new start.
    let moved = |error: anyhow::Error| assert!(format!("{error:#}").contains("have moved"));
    let id = "call-notice:1";
    let refused = store.begin_call_notice_dispatch("a", id, "again", 50).await;
    moved(refused.unwrap_err());
    let refused = store
        .mark_call_notice_unknown("a", id, "why", None, 50)
        .await;
    moved(refused.unwrap_err());
    moved(
        store
            .unsettled_call_notices_page(None, 9)
            .await
            .unwrap_err(),
    );
    moved(store.expire_approvals(50).await.unwrap_err());
    let settled = [(id.to_owned(), "withdrawn".to_owned())];
    let refused = store.update_pending_with_notice_ops("a", &[], &[], &settled, &[], &[]);
    moved(refused.await.unwrap_err());
    // Those of a subagent stay where they are.
    let page = store.unsettled_subagent_notices_page(None, 9).await;
    page.unwrap();
    let stays = [("subagent-notice:s:1".to_owned(), "withdrawn".to_owned())];
    let settled = store.update_pending_with_notice_ops("a", &[], &[], &stays, &[], &[]);
    settled.await.unwrap();
}

/// The old rows hold nothing any more, and those in the ledger do.
#[tokio::test]
async fn only_open_work_in_the_ledger_holds_a_session() {
    let dir = tempfile::tempdir().unwrap();
    let (store, db) = open(dir.path()).await;
    let all = ["runs", "ended", "watched", "told", "free"];
    for (n, id) in (0..).zip(all) {
        store.insert_session(&session(id)).await.unwrap();
        if n < 2 {
            command(&store, n, id, "host-a").await;
        }
    }
    db.execute_batch(
        "PRAGMA foreign_keys=OFF;
         INSERT INTO peer_watches(sender,target,prompt,kind,started_at_ms,generation,
             sender_created_at_ms,target_created_at_ms)
             VALUES ('runs','watched','p','submit',1,'last',1,1);
         INSERT INTO workflow_notices(completion_id,workflow_id,parent_session_id,
             clear_generation,state,notice_text,created_at_ms,updated_at_ms)
         VALUES ('workflow-notice:w','w','told',0,'enqueued','done',3,4);",
    )
    .unwrap();
    let _ledger = move_there(&store, dir.path()).await;
    // Its command ends in the ledger. The old row says "starting" for ever.
    let ledger = rusqlite::Connection::open(dir.path().join("home/home.sqlite3")).unwrap();
    let end = "UPDATE core_tasks_commands SET active=0, held=0 WHERE session='ended'";
    assert_eq!(ledger.execute(end, []).unwrap(), 1);

    for (id, free) in all.into_iter().zip([false, true, false, false, true]) {
        let one = [id.to_owned()];
        let trash = store.trash_idle_sessions(&one, &[], &[], 9);
        assert_eq!(trash.await.unwrap(), free, "{id}");
        store.delete_session(id).await.unwrap();
    }
    // A notice that waits keeps nobody from being purged, as today.
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 3);
    let left = "SELECT group_concat(id, ' ') FROM (SELECT id FROM sessions ORDER BY id)";
    let left: String = db.query_row(left, [], |row| row.get(0)).unwrap();
    assert_eq!(left, "runs watched");
}
