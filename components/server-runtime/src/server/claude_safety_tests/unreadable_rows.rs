//! A session whose row has text that this release cannot read. The others start
//! all the same, and what is stored of it stays as it is.
use super::hub::HubController;
use super::machine::Machine;
use super::{Controller, End};

/// No JSON, as in a damaged file; JSON for SQLite, which checks what is written,
/// but not for this release; and neither a list of messages nor an object.
const BROKEN: [&str; 4] = [
    r#"[{"secret":"#,
    r#"[{"id":"secret\ud800"}]"#,
    r#"[{"secret":1}]"#,
    "null",
];

/// `column` of one session has `text`. With `held` the session is not there,
/// else it works as before without the column.
async fn is_kept(column: &str, text: &str, held: bool) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    for session in ["claude", "beside"] {
        controller.add_session(session).await;
    }
    controller.end(End::Release).await;
    let open = || {
        let db = directory.path().join("matrix.sqlite");
        crate::actor_ledger::Connection::open(db).unwrap()
    };
    {
        let db = open();
        db.execute_batch("PRAGMA ignore_check_constraints=ON")
            .unwrap();
        let change = format!("UPDATE sessions SET {column}=?1 WHERE id='claude'");
        assert_eq!(db.execute(&change, [text]).unwrap(), 1);
    }
    let stored = || {
        let db = open();
        let query = format!("SELECT CAST({column} AS TEXT) FROM sessions WHERE id='claude'");
        db.query_row(&query, [], |row| row.get::<_, String>(0))
            .unwrap()
    };

    let mut before = 0;
    for (round, end) in [End::Release, End::Crash].into_iter().enumerate() {
        let case = format!("{column} {text} {round}");
        let controller = HubController::start(directory.path(), &machine).await;
        controller.start_without_gap();
        controller
            .submit("beside", &format!("b{round}"), "do it")
            .await;
        assert!(machine.wait_for(before + 1).await, "{case}: the other one");
        machine.finish_all();
        let hub = controller.hub();
        assert_eq!(hub.is_left_out("claude"), held, "{case}");
        assert_eq!(hub.session_info("claude").is_none(), held, "{case}");
        if held {
            let row = hub.left_out_row("claude").expect("it is shown");
            assert!(row.history_unavailable.unwrap().contains(column), "{case}");
        }
        let incidents = controller.store().runtime_incidents(50).await.unwrap();
        let mut found = (incidents.iter())
            .filter(|incident| incident.classification == "session_row_unreadable");
        let incident = found.next().expect("an incident");
        assert!(found.next().is_none(), "{case}");
        assert_eq!(incident.session_id.as_deref(), Some("claude"));
        let said = serde_json::to_string(incident).unwrap();
        assert!(said.contains(column) && !said.contains("secret"), "{said}");
        let sent = machine.settled().await;
        assert_eq!(sent.len(), before + 1, "{}", controller.explain().await);
        assert_eq!(stored(), text, "{case}");
        before += 1;
        drop(hub);
        controller.end(end).await;
        assert_eq!(stored(), text, "{case}: after its end");
    }
    if !held {
        let controller = HubController::start(directory.path(), &machine).await;
        controller.start_without_gap();
        controller.submit("claude", "own", "do it").await;
        assert!(machine.wait_for(before + 1).await, "{column}: it works");
        controller.end(End::Crash).await;
    }
}

/// An empty queue in its place would soon be stored, and the messages lost.
#[tokio::test]
async fn an_unreadable_queue_is_never_an_empty_one() {
    for text in BROKEN {
        is_kept("queue", text, true).await;
    }
}

#[tokio::test]
async fn unreadable_drafts_are_kept() {
    for text in BROKEN {
        is_kept("drafts", text, true).await;
    }
}

/// It would run somewhere else, or with other settings than its own.
#[tokio::test]
async fn a_session_does_not_run_without_its_environment_or_settings() {
    for text in &BROKEN[..2] {
        is_kept("execution_binding", text, true).await;
    }
    for text in BROKEN {
        is_kept("config_preferences", text, true).await;
    }
}

#[tokio::test]
async fn a_session_works_without_what_its_worker_reported() {
    for (column, text) in [
        ("config_options", BROKEN[1]),
        ("last_usage", BROKEN[0]),
        ("last_usage", r#""secret""#),
        ("mobile_review_state", BROKEN[0]),
    ] {
        is_kept(column, text, false).await;
    }
}
