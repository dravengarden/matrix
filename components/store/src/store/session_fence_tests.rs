use std::collections::BTreeSet;

use super::*;
use crate::store::{
    ApprovalScopeKind, NewApproval, RecordApprovalOutcome, StorageBackend, Store,
    agent_api_operations::peer_watches::{
        Leased, PeerWatch, PeerWatchAdmission, PeerWatchAdmissionMode, PeerWatchRetarget,
    },
    fixtures::session,
    subagents::{AdmitSubagentStart, AdmitSubagentStartOutcome, SubagentWorkspaceMode},
};

const ROWS: &str = "UPDATE sessions SET queue='[{}]', title='new' WHERE id=";

async fn with_sessions() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"));
    let store = store.await.unwrap();
    store.migrate().await.unwrap();
    for id in ["moved", "stays"] {
        store.insert_session(&session(id)).await.unwrap();
    }
    (store, dir)
}

fn pool(store: &Store) -> &sqlx::SqlitePool {
    match &store.backend {
        StorageBackend::Sqlite(db) => &db.pool,
        StorageBackend::Postgres(_) => unreachable!(),
    }
}

/// Whether the fence refuses this statement. Another error does not count.
async fn refused(store: &Store, statement: &str) -> bool {
    match store.execute_for_test(statement).await {
        Ok(()) => false,
        Err(error) => is_fenced_session_error(&error),
    }
}

async fn names(store: &Store, query: &str) -> Vec<String> {
    sql::query_scalar(query)
        .fetch_all(pool(store))
        .await
        .unwrap()
}

#[tokio::test]
async fn only_what_the_owner_of_the_queue_decides_is_fenced() {
    let (store, _dir) = with_sessions().await;
    store.fence_session_for_test("moved").await.unwrap();
    let columns = names(&store, "SELECT name FROM pragma_table_info('sessions')").await;
    assert!(columns.len() > 30);
    for column in &columns {
        // Another value for every column, whatever it holds.
        for id in ["moved", "stays"] {
            let statement = format!(
                "UPDATE sessions SET {column} = CASE WHEN json_valid({column}) \
                 THEN json_array({column}) ELSE {column} || 'x' END WHERE id='{id}'"
            );
            let fenced = id == "moved" && COLUMNS.contains(&column.as_str());
            assert_eq!(refused(&store, &statement).await, fenced, "{statement}");
        }
        let same = format!("UPDATE sessions SET {column}={column} WHERE id='moved'");
        assert!(!refused(&store, &same).await, "{same}");
    }
    let on = "SELECT DISTINCT tbl_name FROM sqlite_schema \
              WHERE type='trigger' AND instr(sql, 'session_ledger:session:')";
    let on: BTreeSet<_> = names(&store, on).await.into_iter().collect();
    let work = WORK.iter().map(|(table, _)| *table);
    let fenced = TABLES.into_iter().chain(["sessions"]).chain(work);
    let fenced = fenced.map(str::to_owned);
    assert_eq!(on, fenced.collect());
}

#[tokio::test]
async fn nothing_new_waits_in_the_rows_that_a_session_left() {
    let (store, _dir) = with_sessions().await;
    let wakeup = |id: &str| {
        format!(
            "INSERT INTO scheduled_wakeups (session_id, fire_at_ms, prompt) VALUES ('{id}', 1, 'p')"
        )
    };
    let transfer = |id: &str| {
        format!(
            "INSERT INTO session_draft_transfers (transfer_id, session_id, record, answered_at_ms, \
             ended_at_ms) VALUES ('t-{id}', '{id}', '{{}}', 1, 2)"
        )
    };
    let statements = [wakeup("moved"), transfer("moved")];
    for statement in &statements {
        store.execute_for_test(statement).await.unwrap();
    }
    store.fence_session_for_test("moved").await.unwrap();
    for table in TABLES {
        let change = format!("UPDATE {table} SET session_id=session_id WHERE session_id='moved'");
        assert!(refused(&store, &change).await, "{change}");
        let end = format!("DELETE FROM {table} WHERE session_id='moved'");
        store.execute_for_test(&end).await.unwrap();
    }
    for statement in &statements {
        assert!(refused(&store, statement).await, "{statement}");
    }
    assert!(refused(&store, "DELETE FROM sessions WHERE id='moved'").await);
    for statement in [wakeup("stays"), transfer("stays")] {
        store.execute_for_test(&statement).await.unwrap();
    }
    let gone = "DELETE FROM sessions WHERE id='stays'";
    store.execute_for_test(gone).await.unwrap();
}

#[tokio::test]
async fn only_the_transaction_that_opens_a_fence_passes_it() {
    let (store, _dir) = with_sessions().await;
    store.fence_session_for_test("moved").await.unwrap();
    let changes = format!("{ROWS}'moved'");
    let mut tx = sql::begin(pool(&store)).await.unwrap();
    let mark = open(&mut tx, "moved").await.unwrap();
    sql::query(&changes).execute(&mut *tx).await.unwrap();
    close(&mut tx, "moved", &mark).await.unwrap();
    sql::commit(tx).await.unwrap();
    assert!(!refused(&store, &changes).await, "nothing changes any more");
    let again = changes.replace("new", "newer");
    assert!(refused(&store, &again).await);

    // Given up half-way: the fence stands and nothing changed.
    let mut tx = sql::begin(pool(&store)).await.unwrap();
    open(&mut tx, "moved").await.unwrap();
    sql::query(&again).execute(&mut *tx).await.unwrap();
    sql::rollback(tx).await.unwrap();
    assert!(refused(&store, &again).await);

    let mut tx = sql::begin(pool(&store)).await.unwrap();
    assert!(open(&mut tx, "stays").await.is_err(), "it has no fence");
    assert!(close(&mut tx, "moved", "{}").await.is_err(), "it has one");
}

/// Whatever the actor gets is closed to the Hub, or named here with its reason.
#[test]
fn everything_that_moves_is_fenced() {
    use crate::session_import::{COLUMNS as KNOWN, Column};
    use crate::store::session_export::{Rows, TABLES as FOUND};
    let still_the_hubs = [
        // The Hub shows it from what the worker says.
        "status",
        // Nobody changes it.
        "created_at_ms",
    ];
    let columns = KNOWN.iter().filter(|(_, is)| matches!(is, Column::Moves));
    let moves: BTreeSet<_> = columns.map(|(name, _)| *name).collect();
    let fenced: BTreeSet<_> = COLUMNS.into_iter().chain(still_the_hubs).collect();
    assert_eq!(moves, fenced);

    let tables = FOUND.iter().filter(|(_, _, is)| *is == Rows::Moves);
    let moves: BTreeSet<_> = tables.map(|(name, _, _)| *name).collect();
    // The Hub goes on writing the evidence of prompts. An open wakeup refuses
    // the move, and a new one must not come behind it.
    let mut closed = moves.clone();
    assert!(closed.remove("prompt_dispatches") && closed.insert("scheduled_wakeups"));
    assert_eq!(closed, BTreeSet::from(TABLES));
}

/// Every row that keeps a session from moving is refused as new work, or named
/// here with its reason.
#[tokio::test]
async fn new_work_is_fenced_wherever_a_session_has_a_part_in_it() {
    use crate::store::session_export::{Rows, TABLES as FOUND};
    let still_written = |table: &str| {
        // How the work ended. That must never get lost.
        table.ends_with("_notices")
            // Its owner writes it anew for work that did start.
            || table == "session_work_leases"
    };
    let work = FOUND.iter().filter(|(_, _, is)| *is == Rows::Work);
    let work: BTreeSet<_> = work
        .map(|(table, column, _)| (*table, *column))
        .filter(|(table, _)| !still_written(table))
        .collect();
    let all = WORK.iter();
    let all = all.flat_map(|(table, columns)| columns.iter().map(|column| (*table, *column)));
    let fenced: BTreeSet<_> = all.collect();
    assert_eq!(work, fenced);

    let (store, _dir) = with_sessions().await;
    store.fence_session_for_test("moved").await.unwrap();
    for (table, column) in &fenced {
        // The other columns are empty. The fence speaks before they do.
        for id in ["moved", "stays"] {
            let new = format!("INSERT INTO {table} ({column}) VALUES ('{id}')");
            assert_eq!(refused(&store, &new).await, id == "moved", "{new}");
        }
        // What is there can change, end and go.
        let on = format!(
            "SELECT upper(sql) FROM sqlite_schema WHERE type='trigger' AND tbl_name='{table}' \
             AND instr(sql, 'session_ledger:session:')"
        );
        for trigger in names(&store, &on).await {
            let handoff = "BEFORE UPDATE OF SENDER ON PEER_WATCHES";
            let new = format!("BEFORE INSERT ON {}", table.to_uppercase());
            assert!(
                trigger.contains(&new) || trigger.contains(handoff),
                "{trigger}"
            );
        }
    }
}

fn watch(sender: &str, target: &str, prompt: &str) -> PeerWatch {
    PeerWatch {
        sender: sender.into(),
        target: target.into(),
        prompt: prompt.into(),
        owner: None,
        kind: "submit".into(),
        started_at_ms: 1,
        generation: "g".into(),
        sender_created_at_ms: None,
        target_created_at_ms: None,
        terminal: None,
        reminders: String::new(),
    }
}

/// The callers hear a reason, and not the error of a trigger.
#[tokio::test]
async fn whoever_asks_for_new_work_hears_that_the_session_has_moved() {
    let (store, _dir) = with_sessions().await;
    store.insert_session(&session("third")).await.unwrap();
    let approval = |id: &str| NewApproval {
        approval_id: format!("apr-{id}"),
        parent_session_id: "moved".into(),
        request_id: id.into(),
        scope_kind: ApprovalScopeKind::Policy,
        scope_value: "codex".into(),
        request_fingerprint: "fp".into(),
        agent: "codex".into(),
        purpose_json: "{}".into(),
        summary: "look".into(),
        reason: "policy".into(),
        preset: None,
        deferred_call_json: None,
        expires_at_ms: 100,
        now_ms: 1,
    };
    let subagent = |id: &str| AdmitSubagentStart {
        subagent_id: format!("sub-{id}"),
        parent_session_id: "moved".into(),
        child_session_id: format!("child-{id}"),
        operation_id: id.into(),
        args_hash: "h".into(),
        owner_user_id: "owner".into(),
        provider_account_id: String::new(),
        runtime_machine_id: "host-a".into(),
        target_machine_id: "host-a".into(),
        type_name: "research".into(),
        role: "reader".into(),
        workspace_mode: SubagentWorkspaceMode::Share,
        model: None,
        enable_write_tools: false,
        enable_mcp_tools: false,
        prompt_preview: "look".into(),
        clear_generation: 0,
        now_ms: 1,
    };
    let live = PeerWatchAdmissionMode::Live;
    let first = store.admit_subagent_start(subagent("a")).await.unwrap();
    assert!(matches!(first, AdmitSubagentStartOutcome::Admitted(_)));
    let old = watch("stays", "third", "p");
    let first = store.admit_peer_watch(&old, live).await.unwrap();
    assert_eq!(first, PeerWatchAdmission::Admitted);

    store.fence_session_for_test("moved").await.unwrap();
    let again = store.admit_subagent_start(subagent("a")).await.unwrap();
    assert!(matches!(again, AdmitSubagentStartOutcome::Replayed(_)));
    let new = store.admit_subagent_start(subagent("b")).await.unwrap();
    assert!(matches!(new, AdmitSubagentStartOutcome::ParentHasMoved));
    let new = store.record_pending_approval(&approval("a")).await.unwrap();
    assert_eq!(new, RecordApprovalOutcome::ParentHasMoved);
    assert!(!store.take_work_lease("moved", "swarm", "s").await.unwrap());
    for (new, refused) in [
        (
            watch("moved", "stays", "p"),
            PeerWatchAdmission::SenderUnavailable,
        ),
        (
            watch("stays", "moved", "p"),
            PeerWatchAdmission::TargetUnavailable,
        ),
    ] {
        assert_eq!(store.admit_peer_watch(&new, live).await.unwrap(), refused);
    }
    // The watch stays with the session that has it, and the handoff asks again.
    let given = store.retarget_peer_watch(&old, "moved").await.unwrap();
    assert_eq!(given, PeerWatchRetarget::Unavailable);
    let there = store.peer_watch_exists("stays", "third", "p", "g").await;
    assert!(there.unwrap());
}

async fn mark(store: &Store, id: &str, state: &str) {
    let mark = format!(
        "UPDATE settings SET value='{{\"state\":\"{state}\",\"generation\":1}}' \
         WHERE key='session_ledger:session:{id}'"
    );
    store.execute_for_test(&mark).await.unwrap();
}

/// Each of the two may be with the Hub or with an actor. Only a session whose mark says
/// that it has moved takes a watch with a lease, and only the Hub's one without.
#[tokio::test]
async fn a_watch_passes_the_fence_only_with_the_lease_of_each_actor() {
    use PeerWatchAdmission::{Admitted, SenderUnavailable, TargetUnavailable};
    let (store, _dir) = with_sessions().await;
    for id in ["other", "both"] {
        store.insert_session(&session(id)).await.unwrap();
    }
    for id in ["moved", "both"] {
        store.fence_session_for_test(id).await.unwrap();
        mark(&store, id, "moved").await;
    }
    // Nobody keeps the old row up to date.
    let trashed = "UPDATE sessions SET trashed_at_ms=1 WHERE id IN ('moved', 'both')";
    store.execute_for_test(trashed).await.unwrap();
    let live = PeerWatchAdmissionMode::Live;
    let leased = |sender, target| Leased { sender, target };
    let asked = async |sender: &str, target: &str, with| {
        let new = watch(sender, target, "p");
        let admitted = store.admit_leased_peer_watch(&new, live, with);
        admitted.await.unwrap()
    };
    let none = leased(false, false);
    assert_eq!(asked("moved", "stays", none).await, SenderUnavailable);
    assert_eq!(asked("stays", "moved", none).await, TargetUnavailable);
    let both = leased(true, true);
    assert_eq!(asked("stays", "moved", both).await, SenderUnavailable);
    assert_eq!(asked("moved", "stays", both).await, TargetUnavailable);
    assert!(store.watches_in_main().await.unwrap().unwrap().is_empty());

    assert_eq!(asked("stays", "other", none).await, Admitted);
    assert_eq!(asked("moved", "stays", leased(true, false)).await, Admitted);
    assert_eq!(asked("stays", "moved", leased(false, true)).await, Admitted);
    assert_eq!(asked("moved", "both", both).await, Admitted);
    // The fences are back.
    for id in ["moved", "both"] {
        assert!(refused(&store, &format!("{ROWS}'{id}'")).await);
    }

    // One that takes over has granted a lease first, too.
    let old = watch("stays", "other", "p");
    let given = store.retarget_leased_peer_watch(&old, "both", true).await;
    assert!(matches!(given.unwrap(), PeerWatchRetarget::Moved { .. }));
    assert!(refused(&store, &format!("{ROWS}'both'")).await);
    let given = store.retarget_leased_peer_watch(&old, "stays", true).await;
    assert_eq!(given.unwrap(), PeerWatchRetarget::Unavailable);

    // On its way, or held: whatever anybody granted.
    for state in ["moving", "held"] {
        mark(&store, "moved", state).await;
        let new = watch("moved", "stays", state);
        let admitted = store.admit_leased_peer_watch(&new, live, leased(true, false));
        assert_eq!(admitted.await.unwrap(), SenderUnavailable, "{state}");
        assert!(refused(&store, &format!("{ROWS}'moved'")).await);
    }
}
