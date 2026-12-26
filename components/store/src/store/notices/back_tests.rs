//! The way back: the main Store has everything again, or the ledger still has it.
use rusqlite::params;

use super::*;
use crate::store::managed_calls::Leased;

const TABLES: [&str; 17] = [
    "managed_agent_calls",
    "managed_review_inputs",
    "managed_review_sources",
    "managed_call_approvals",
    "managed_call_approval_revisions",
    "background_commands",
    "standalone_browsers",
    "standalone_browser_operations",
    "workflows",
    "workflow_agents",
    "workflow_rpc_receipts",
    "workflow_events",
    "managed_call_notices",
    "background_command_notices",
    "workflow_notices",
    "peer_notices",
    "approval_notices",
];

/// Work of every kind that is over, with each kind of row that it can have.
const OVER: &str = r#"
    INSERT INTO managed_review_inputs VALUES('a','in-1','c');
    INSERT INTO managed_review_sources VALUES('a','d','c');
    INSERT INTO managed_call_approvals(approval_id,parent_session_id,request_id,scope_kind,
        scope_value,request_fingerprint,agent,state,decision,expires_at_ms,created_at_ms,
        updated_at_ms)
    VALUES('p1','a','r1','preset','x','fp','codex','discarded','decline',9,1,2),
          ('p2','a','r2','preset','y','fp','codex','expired',NULL,9,1,2);
    INSERT INTO managed_call_approval_revisions VALUES('a',3) ON CONFLICT DO UPDATE
        SET prompt_revision=3;
    INSERT INTO background_commands(command_id,session_id,owner_user_id,provider_account_id,
        target_machine_id,operation_id,args_hash,clear_generation,command_preview,cwd,state,
        cleanup_state,exit_code,output_preview,output_total_bytes,output_truncated,
        created_at_ms,started_at_ms,deadline_ms,finished_at_ms,updated_at_ms)
    VALUES('m1','a','o','x','host-a','op-1','h',2,'ls "é"','/tmp','completed','confirmed',0,
           'done',4,1,1,2,99,3,3),
          ('m2','b','o','x','host-a','op-2','h',0,'ls','/tmp','failed','confirmed',NULL,
           NULL,0,0,1,NULL,99,3,3);
    INSERT INTO standalone_browsers(owner_user_id,browser_id,label,machine_id,instance_id,
        start_url,position,created_ms,revision)
    VALUES('o','brw-1','x','host-a','i','https://example.com',1,1,4);
    INSERT INTO standalone_browser_operations VALUES('o','op','h','{"a":[1,"b"]}',5);
    INSERT INTO workflows(workflow_id,run_incarnation,parent_session_id,owner_user_id,
        runtime_machine_id,target_machine_id,operation_id,args_hash,description,cwd,state,
        cleanup_state,target_cleanup_confirmed,handoff_state,exit_code,output_tail,deadline_ms,
        created_at_ms,started_at_ms,finished_at_ms,updated_at_ms)
    VALUES('w','run','a','o','host-a','host-b','op','h','what','/tmp','completed','confirmed',1,
           'async_enqueued',0,'out',99,1,2,5,5);
    INSERT INTO workflow_agents(agent_id,workflow_id,parent_session_id,session_id,owner_user_id,
        runtime_machine_id,target_machine_id,create_rpc_id,type_name,workspace_mode,
        workspace_path,model,state,runtime_cleanup_confirmed,target_cleanup_confirmed,
        session_soft_deleted,cleanup_state,turn_count,created_at_ms,updated_at_ms,closed_at_ms)
    VALUES('g2','w','a','s2','o','host-a','host-b','rpc-1','t','inherit','/w','m','killed',1,1,1,
           'confirmed',1,2,4,4),
          ('g1','w','a','s1','o','host-a','host-b','rpc-2','t','inherit','/w','m','failed',1,1,1,
           'confirmed',1,3,4,4);
    INSERT INTO workflow_rpc_receipts VALUES
        ('w','rpc-1','agent_run','h','completed','{"x":1}','g2',2,3),
        ('w','rpc-2','agent_run','h','failed',NULL,'g1',2,3);
    INSERT INTO workflow_events VALUES('w',1,'phase','one','begin',2),('w',2,'log',NULL,'x',3);
    INSERT INTO background_command_notices(completion_id,command_id,parent_session_id,
        clear_generation,state,echo_seq,reason,notice_text,created_at_ms,updated_at_ms)
    VALUES('bg-command-notice:m1','m1','a',2,'consumed',7,'turn_completed','done "m1"',3,4);
    INSERT INTO workflow_notices(completion_id,workflow_id,parent_session_id,clear_generation,
        state,reason,notice_text,created_at_ms,updated_at_ms)
    VALUES('workflow-notice:w','w','a',0,'consumed','result_read','over',5,6);
    INSERT INTO peer_notices(completion_id,parent_session_id,notice_kind,state,echo_seq,reason,
        notice_text,delivery_cmid,created_at_ms,updated_at_ms)
    VALUES('session-notice:1','b','single','consumed',8,'turn_completed','x','session-notice:2',5,6);
    INSERT INTO approval_notices(completion_id,approval_id,parent_session_id,outcome,state,reason,
        notice_text,created_at_ms,updated_at_ms)
    VALUES('approval-notice:p1:declined','p1','a','declined','consumed','turn_completed','no',2,3);
"#;

/// Every column of every row in the main Store.
pub(super) fn dump(db: &Connection) -> Vec<(&'static str, Vec<String>)> {
    TABLES
        .into_iter()
        .map(|table| {
            let pairs: String = db
                .query_row(
                    "SELECT group_concat(quote(name)||','||name) FROM pragma_table_info(?)",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            let rows = format!("SELECT json_object({pairs}) FROM {table} ORDER BY 1");
            let mut query = db.prepare(&rows).unwrap();
            let rows = query.query_map([], |row| row.get(0)).unwrap();
            (table, rows.map(Result::unwrap).collect())
        })
        .collect()
}

impl Host {
    /// Finished work of every kind, which has just gone to the ledger.
    pub(super) async fn moved(dir: &Path) -> (Self, Vec<(&'static str, Vec<String>)>) {
        let host = Self::new(dir).await;
        host.main("DELETE FROM settings WHERE key LIKE 'session_ledger:session:%'");
        let (mut now, request) = managed_call(["a", "d", "b", "r2"], "again", false, 3);
        host.store.admit_managed_call(&now, &request).await.unwrap();
        for step in [State::Starting, State::Running, State::Failed] {
            let next = managed_call_in(&now, step, 4);
            assert!(host.store.advance_managed_call(&now, &next).await.unwrap());
            now = next;
        }
        host.main(OVER);
        for id in ["a", "b"] {
            host.store.fence_session_for_test(id).await.unwrap();
        }
        host.main(
            "UPDATE settings SET value='{\"state\":\"moved\",\"generation\":1}'
            WHERE key LIKE 'session_ledger:session:%'",
        );
        host.ledger_file().execute_batch(LEASES).unwrap();
        let before = dump(&host.db);
        for (table, rows) in &before {
            assert!(!rows.is_empty(), "{table}");
        }
        host.goes(DomainPlace::Home).await;
        (host, before)
    }

    pub(super) async fn goes(&self, to: DomainPlace) {
        self.ask(to).await.unwrap();
        let asked = self.start().await.unwrap();
        assert_eq!((asked.step, asked.reason), (Step::Done, None));
        assert_eq!(self.store.work_place().await, to);
    }

    /// The ledger, as another process sees it.
    pub(super) fn ledger_file(&self) -> Connection {
        Connection::open(self.dir.join("home/home.sqlite3")).unwrap()
    }

    pub(super) fn takes(&self, change: &str) -> bool {
        let probe = self.db.unchecked_transaction().unwrap();
        probe.execute(change, []).is_ok()
    }
}

/// The main Store refuses the first change while the ledger has the calls. The second
/// one is of a session with an actor, and always refused.
const FENCED: [&str; 2] = [
    "UPDATE managed_agent_calls SET dismissed=1",
    "INSERT INTO managed_call_approvals(approval_id,parent_session_id,request_id,scope_kind,
        scope_value,request_fingerprint,agent,state,expires_at_ms,created_at_ms,updated_at_ms)
     VALUES('new','a','r9','preset','x','f','codex','expired',9,1,2)",
];

#[tokio::test]
async fn every_column_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let (host, before) = Host::moved(dir.path()).await;
    // First over the old rows. Then into empty tables, as for work that began in the
    // ledger, with one row that the ledger has removed.
    for empty in [false, true] {
        if empty {
            host.goes(DomainPlace::Home).await;
            assert!(!host.takes(FENCED[0]));
            host.main("PRAGMA foreign_keys=OFF");
            for table in TABLES {
                host.main(&format!("DELETE FROM {table}"));
            }
            assert_eq!(host.session_rows(), 0);
        }
        host.goes(DomainPlace::Main).await;
        for (now, before) in dump(&host.db).iter().zip(&before) {
            assert_eq!(now, before);
        }
        assert_eq!(FENCED.map(|change| host.takes(change)), [true, false]);
        let left: i64 = host
            .ledger_file()
            .query_row(
                "SELECT (SELECT count(*) FROM core_calls_records)+
                    (SELECT count(*) FROM core_tasks_commands)+
                    (SELECT count(*) FROM core_workflows_runs)+
                    (SELECT count(*) FROM core_notices_rows)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }
    // A later start finds them there.
    drop(host);
    let host = Host::open(dir.path()).await;
    assert_eq!(host.store.work_place().await, DomainPlace::Main);
    assert_eq!(dump(&host.db), before);
}

/// A row that an actor wrote has no old columns, and one that the ledger removed is
/// not there afterwards.
#[tokio::test]
async fn what_the_actors_did_comes_back_too() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _) = Host::moved(dir.path()).await;
    host.ledger_file()
        .execute_batch(
            "UPDATE core_notices_rows SET old='';
             UPDATE core_calls_records SET dismissed=1 WHERE call='c';
             DELETE FROM core_tasks_commands WHERE command='m2';",
        )
        .unwrap();
    host.goes(DomainPlace::Main).await;
    let text = |sql: &str| host.db.query_row(sql, [], |row| row.get::<_, String>(0));
    assert_eq!(
        text("SELECT group_concat(command_id) FROM background_commands").unwrap(),
        "m1"
    );
    assert_eq!(
        text("SELECT group_concat(call_id||dismissed) FROM managed_agent_calls ORDER BY call_id")
            .unwrap(),
        "c1,d0"
    );
    assert_eq!(
        text("SELECT outcome||state||notice_text FROM approval_notices").unwrap(),
        "declinedconsumed"
    );
    assert_eq!(
        text("SELECT notice_kind||delivery_cmid||echo_seq FROM peer_notices").unwrap(),
        "singlesession-notice:28"
    );
    // And there again.
    host.goes(DomainPlace::Home).await;
    host.goes(DomainPlace::Main).await;
}

/// The sessions stay with their actors, and go on with the rows of the main Store.
#[tokio::test]
async fn a_session_with_an_actor_goes_on_after_the_way_back() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _) = Host::moved(dir.path()).await;
    let there = host.store.managed_call("a", "c").await.unwrap().unwrap();
    host.goes(DomainPlace::Main).await;
    let marks = "SELECT count(*) FROM settings WHERE key LIKE 'session_ledger:session:%'";
    let marks: i64 = host.db.query_row(marks, [], |row| row.get(0)).unwrap();
    assert_eq!(marks, 2);
    let here = host.store.managed_call("a", "c").await.unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(here).unwrap(),
        serde_json::to_value(there).unwrap()
    );
    assert_eq!(
        host.store.managed_calls("a", None).await.unwrap().len(),
        2,
        "its list has both"
    );
    // Nobody is told of the old ones again.
    let notice = host.store.call_notice_delivery("a", "c").await.unwrap();
    let state = "SELECT state FROM managed_call_notices WHERE call_id='c'";
    let state: String = host.db.query_row(state, [], |row| row.get(0)).unwrap();
    assert!(notice.is_some());
    assert_eq!(state, "consumed");

    // New work needs a lease, as before the way there.
    let (queued, request) = managed_call(["a", "n", "b", "r3"], "more", true, 9);
    let refused = host.store.admit_managed_call(&queued, &request).await;
    assert!(refused.is_err());
    let leased = Leased {
        parent: true,
        child: true,
        ..Leased::default()
    };
    let admitted = host
        .store
        .admit_leased_managed_call(&queued, &request, None, leased);
    admitted.await.unwrap();
    let failed = managed_call_in(&queued, State::Failed, 10);
    let moved = host.store.advance_managed_call(&queued, &failed);
    assert!(moved.await.unwrap());
}

/// Each kind of open work alone, wherever only the ledger knows it.
#[tokio::test]
async fn open_work_in_the_ledger_refuses_the_way_back() {
    let dir = tempfile::tempdir().unwrap();
    let (host, before) = Host::moved(dir.path()).await;
    host.ask(DomainPlace::Main).await.unwrap();
    let ledger = host.ledger_file();
    // A watch alone, open or with a result that waits, although nobody holds a lease.
    for result in ["NULL,NULL", "'over',5"] {
        let watch = format!(
            "INSERT INTO core_watches_rows(sender,target,prompt,kind,started_at_ms,work,offered,
                 result,settled_at_ms,reminders)
             VALUES('a','b','p','submit',1,'w',0,{result},'{{}}')"
        );
        ledger.execute(&watch, []).unwrap();
        let said = why(host.start().await);
        assert_eq!(said, "work is open: 1 peer watch (a|b|p)");
        assert_eq!(host.store.work_place().await, DomainPlace::Home);
        assert_eq!(dump(&host.db), before);
        assert_eq!(
            ledger.execute("DELETE FROM core_watches_rows", []).unwrap(),
            1
        );
    }
    for (open, over, name) in [
        (
            "UPDATE core_calls_records SET active=1 WHERE call='c'",
            "UPDATE core_calls_records SET active=0",
            "managed call",
        ),
        (
            "UPDATE core_calls_approvals SET live=1,state='waiting' WHERE approval='p2'",
            "UPDATE core_calls_approvals SET live=0,state='expired' WHERE approval='p2'",
            "pending approval",
        ),
        (
            "INSERT INTO core_calls_occurrences VALUES('k','o','a','x','y','z',1,2)",
            "DELETE FROM core_calls_occurrences",
            "push",
        ),
        (
            "UPDATE core_tasks_commands SET held=1 WHERE command='m1'",
            "UPDATE core_tasks_commands SET held=0",
            "background command",
        ),
        (
            "UPDATE core_workflows_runs SET held=1",
            "UPDATE core_workflows_runs SET held=0",
            "workflow",
        ),
        (
            "UPDATE core_tasks_browsers SET pending=1",
            "UPDATE core_tasks_browsers SET pending=0",
            "browser",
        ),
        (
            "UPDATE core_notices_rows SET state='enqueued' WHERE notice='call-notice:c'",
            "UPDATE core_notices_rows SET state='consumed' WHERE notice='call-notice:c'",
            "managed call notice",
        ),
        (
            "INSERT INTO deliveries(epoch,kind,receipt,recipient,payload,at_ms,due_at_ms)
             VALUES(1,'message',1,'notices:a',x'00',1,1)",
            "DELETE FROM deliveries",
            "message on its way",
        ),
        (
            "INSERT INTO core_session_leases VALUES('a','call','c','kept')",
            "DELETE FROM core_session_leases",
            "lease of a call",
        ),
        (
            "INSERT INTO core_session_notices VALUES('a','call-notice:c','sent')",
            "DELETE FROM core_session_notices",
            "notice in a session",
        ),
    ] {
        ledger.execute(open, []).unwrap();
        let said = why(host.start().await);
        assert!(said.contains(&format!("1 {name} (")), "{name}: {said}");
        assert_eq!(host.store.work_place().await, DomainPlace::Home);
        assert_eq!(dump(&host.db), before, "{name}");
        ledger.execute(over, params![]).unwrap();
    }
    assert_eq!(host.start().await.unwrap().step, Step::Done);
}

#[tokio::test]
async fn work_that_starts_during_the_way_back_stops_it_or_is_refused() {
    for point in [
        "before the main commit",
        "after the main commit",
        "before the ledger commit",
    ] {
        for in_ledger in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (host, before) = Host::moved(dir.path()).await;
            host.ask(DomainPlace::Main).await.unwrap();
            let (file, change) = if in_ledger {
                let lease = "INSERT INTO core_session_leases VALUES('a','watch','w','granted')";
                (host.dir.join("home/home.sqlite3"), lease)
            } else {
                (host.dir.join("main.sqlite"), WATCH)
            };
            let began = Arc::new(Mutex::new(None));
            let seen = Arc::clone(&began);
            let begins = move || {
                let db = Connection::open(&file).unwrap();
                *seen.lock().unwrap() = Some(db.execute(change, []).is_ok());
            };
            let asked = meanwhile_at(point, begins, host.start()).await.unwrap();
            let began = began.lock().unwrap().expect("the point was reached");
            assert_eq!(began, in_ledger, "{point}");
            let back = host.store.work_place().await == DomainPlace::Main;
            assert_eq!(back, !began, "{point}");
            assert_eq!(asked.step == Step::Done, back, "{point}");
            assert_eq!(host.takes(FENCED[0]), back, "{point}");
        assert_eq!(host.takes(DEFINITION), back, "{point}");
            assert_eq!(dump(&host.db), before, "{point}");
        }
    }
}

const POINTS: [(&str, bool); 4] = [
    ("before the main commit", false),
    ("after the main commit", false),
    ("before the ledger commit", false),
    ("after the ledger commit", true),
];

#[tokio::test]
async fn a_failed_way_back_is_known_and_tried_again() {
    for (point, back) in POINTS {
        let dir = tempfile::tempdir().unwrap();
        let (host, before) = Host::moved(dir.path()).await;
        host.ask(DomainPlace::Main).await.unwrap();
        let asked = failing_at(point, host.start()).await.unwrap();
        assert_eq!(asked.step == Step::Done, back, "{point}");
        assert_eq!(host.takes(FENCED[0]), back, "{point}");
        assert_eq!(host.takes(DEFINITION), back, "{point}");
        assert_eq!(host.start().await.unwrap().step, Step::Done, "{point}");
        assert_eq!(host.store.work_place().await, DomainPlace::Main);
        assert_eq!(dump(&host.db), before, "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_way_back_leaves_the_work_on_one_side() {
    let all = [("after the note", false)]
        .into_iter()
        .chain(POINTS)
        .chain([
            ("before the end is noted", true),
            ("between the last marks", true),
            ("after the end is noted", true),
            ("before the answer is noted", true),
        ]);
    for (point, back) in all {
        let dir = tempfile::tempdir().unwrap();
        let (host, before) = Host::moved(dir.path()).await;
        host.ask(DomainPlace::Main).await.unwrap();
        drop(host);
        kill_a_start_at(point, dir.path());

        let host = Host::open(dir.path()).await;
        let place = host.store.work_place().await;
        assert_eq!(place == DomainPlace::Main, back, "{point}");
        assert_eq!(host.takes(FENCED[0]), back, "{point}");
        assert_eq!(host.takes(DEFINITION), back, "{point}");
        let step = if back { Step::Done } else { Step::Stopped };
        assert_eq!(host.start().await.unwrap().step, step, "{point}");
        assert_eq!(host.store.work_place().await, place, "{point}");
        if !back {
            host.goes(DomainPlace::Main).await;
        }
        assert_eq!(dump(&host.db), before, "{point}");
    }
}
