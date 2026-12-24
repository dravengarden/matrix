//! The notices of a moved session follow its rows in the ledger as they
//! followed the Hub's own batches.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use rand::{Rng as _, SeedableRng as _, rngs::StdRng};
use rusqlite::Connection;
use serde_json::json;

use super::import::Old;
use super::{directory, open_home};
use crate::actor_ledger::Ledger;
use crate::agent_model::Event;
use crate::model::Envelope;
use crate::prompt_origin::{DeliveryOrigin, PromptDispatchRecord};
use crate::store::fixtures::{random_notice_echoes, session};
use crate::store::notices::rules::{Answers, Notice, project};
use crate::store::{
    ECHO_UNREADABLE, NoticeClaimRelease, NoticeDeliveryState, NoticeEchoEvidence, Store,
};
use crate::transcript::import::{Handover, finish};

const TABLES: [&str; 3] = [
    "managed_call_notices",
    "background_command_notices",
    "peer_notices",
];

fn enqueue(db: &Connection, id: &str) -> Vec<String> {
    db.execute_batch(&format!(
        "INSERT INTO managed_call_notices(completion_id,call_id,parent_session_id,state,
             created_at_ms,updated_at_ms)
         VALUES ('call-notice:{id}-a','{id}-a','{id}','enqueued',1,1),
                ('call-notice:{id}-b','{id}-b','{id}','enqueued',1,1);
         INSERT INTO background_command_notices(completion_id,command_id,parent_session_id,
             clear_generation,state,notice_text,created_at_ms,updated_at_ms)
         VALUES ('bg-command-notice:{id}','{id}','{id}',0,'enqueued','',1,1);
         INSERT INTO peer_notices(completion_id,parent_session_id,notice_kind,state,notice_text,
             delivery_cmid,created_at_ms,updated_at_ms)
         VALUES ('session-notice:{id}-first','{id}','single','enqueued','','session-notice:{id}',1,1),
                ('session-notice:{id}-never-sent','{id}','single','enqueued','',NULL,1,1);"
    ))
    .unwrap();
    vec![
        format!("call-notice:{id}-a"),
        format!("call-notice:{id}-b"),
        format!("bg-command-notice:{id}"),
        format!("session-notice:{id}"),
        format!("session-notice:{id}-never-sent"),
    ]
}

/// The notices of a session, with the time of their last change.
fn notices(db: &Connection, id: &str) -> Vec<(String, String)> {
    let mut all = Vec::new();
    for table in TABLES {
        let sql = format!(
            "SELECT completion_id, state || ' ' || coalesce(reason,'') || ' ' ||
                 coalesce(echo_seq,''), updated_at_ms
             FROM {table} WHERE parent_session_id=? ORDER BY completion_id"
        );
        let mut query = db.prepare(&sql).unwrap();
        let rows = query.query_map([id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        });
        for row in rows.unwrap() {
            let (notice, state, at_ms) = row.unwrap();
            all.push((format!("{notice} {state}"), at_ms.to_string()));
        }
    }
    all
}

fn states(notices: &[(String, String)]) -> Vec<&str> {
    notices.iter().map(|(state, _)| state.as_str()).collect()
}

async fn sent(old: &Old, id: &str) {
    let origin = DeliveryOrigin::cowboy("session_notice");
    let dispatch = PromptDispatchRecord {
        session_id: id.to_owned(),
        cmid: format!("session-notice:{id}"),
        origin: origin.clone(),
        trigger: origin,
        dispatched_at_ms: 1,
        undelivered_retired: false,
        dispatch_seq: 0,
    };
    old.store.record_prompt_dispatch(&dispatch).await.unwrap();
}

#[tokio::test]
async fn the_notices_of_a_moved_session_follow_its_rows() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    let mut reached = BTreeSet::new();
    let mut located = false;
    for seed in 0..60 {
        let id = format!("s{seed}");
        old.store.insert_session(&session(&id)).await.unwrap();
        sent(&old, &id).await;
        let cmids = enqueue(&old.db, &id);
        let mut rng = StdRng::seed_from_u64(seed);
        let events: Vec<Envelope> = random_notice_echoes(&mut rng, &id, &cmids);
        // The Hub's own batches settle the notices.
        let next = HashMap::from([(id.clone(), u64::try_from(events.len()).unwrap())]);
        for event in &events {
            let event = std::slice::from_ref(event);
            old.store.upsert_event_batch(event, &next).await.unwrap();
        }
        let expected = notices(&old.db, &id);
        reached.extend(
            expected
                .iter()
                .map(|(state, _)| state.split(' ').nth(2).unwrap_or_default().to_owned()),
        );

        // The same session with its rows in the ledger only.
        for table in TABLES {
            let sql = format!("DELETE FROM {table} WHERE parent_session_id=?");
            old.db.execute(&sql, [&id]).unwrap();
        }
        enqueue(&old.db, &id);
        let refused = old.store.project_moved_notices(&id, 0).await;
        assert!(refused.is_err(), "it has not moved");
        let moved = finish(&old.gate, &old.store, &ledger, &id, Handover::default(), 5).await;
        assert!(moved.unwrap().is_some());
        old.db.execute("DELETE FROM events", []).unwrap();
        if !located {
            // Unreadable is not the same as empty.
            let waiting = notices(&old.db, &id);
            let error = old.store.project_moved_notices(&id, 0).await.unwrap_err();
            assert!(format!("{error:#}").contains("transcript_unavailable"));
            assert_eq!(notices(&old.db, &id), waiting);
            old.store
                .locate_transcripts(home.path().to_owned())
                .await
                .unwrap();
            located = true;
        }
        let end = old.store.project_moved_notices(&id, 0).await.unwrap();
        assert_eq!(end, next[&id]);
        let once = notices(&old.db, &id);
        assert_eq!(states(&once), states(&expected), "seed {seed}");

        // A lost position reads rows again.
        for from in [0, rng.gen_range(0..end), end] {
            assert_eq!(
                old.store.project_moved_notices(&id, from).await.unwrap(),
                end
            );
            assert_eq!(notices(&old.db, &id), once, "seed {seed} from {from}");
        }
    }
    for reason in [
        "turn_completed",
        "turn_not_completed",
        "worker_stopped",
        "superseded_by_user_turn",
    ] {
        assert!(reached.contains(reason), "{reason}: {reached:?}");
    }
}

fn event(seq: u64, cmid: Option<&str>, event: serde_json::Value) -> Envelope {
    Envelope {
        session_id: "s".into(),
        seq,
        event: serde_json::from_value(event).unwrap(),
        cmid: cmid.map(str::to_owned),
    }
}

fn prompt(seq: u64, cmid: &str, text: &str) -> Envelope {
    let update = json!({"sessionUpdate": "user_message_chunk",
        "content": {"type": "text", "text": text}});
    event(seq, Some(cmid), json!({"kind": "update", "update": update}))
}

fn end(seq: u64) -> Envelope {
    event(
        seq,
        None,
        json!({"kind": "turn_end", "stop_reason": "end_turn"}),
    )
}

/// Session `s` with these rows in the ledger only, and its notices as they were
/// before the first of them.
async fn moved(home: &Path, rows: &[Envelope]) -> Old {
    let old = Old::new().await;
    let ledger = Ledger::start(open_home(home));
    old.store.insert_session(&session("s")).await.unwrap();
    sent(&old, "s").await;
    let next = HashMap::from([("s".to_owned(), u64::try_from(rows.len()).unwrap())]);
    old.store.upsert_event_batch(rows, &next).await.unwrap();
    enqueue(&old.db, "s");
    let moved = finish(&old.gate, &old.store, &ledger, "s", Handover::default(), 5).await;
    assert!(moved.unwrap().is_some());
    old.db.execute("DELETE FROM events", []).unwrap();
    old.store.locate_transcripts(home.to_owned()).await.unwrap();
    old
}

#[tokio::test]
async fn a_row_that_cannot_be_decoded_leaves_only_its_own_notices_unconfirmed() {
    let home = directory();
    let rows = [
        prompt(0, "call-notice:s-a", "a"),
        end(1),
        end(2),
        prompt(3, "call-notice:s-b", "b"),
        end(4),
        prompt(5, "session-notice:s", "peer"),
        end(6),
    ];
    let old = moved(home.path(), &rows).await;
    let ledger = Connection::open(home.path().join("home.sqlite3")).unwrap();
    // A newer release wrote an event of a new kind, and the echo of `b` in a way
    // that this one cannot read.
    ledger
        .execute_batch(
            r#"UPDATE core_transcript_rows SET event_kind='turn_over',
                   payload='{"kind":"turn_over"}' WHERE seq=1;
               UPDATE core_transcript_rows SET payload='{"kind":"update","upd' WHERE seq=3;"#,
        )
        .unwrap();
    // The command's notice was handed over before the first of the two, that of
    // `late` after both.
    old.db
        .execute_batch(
            "UPDATE background_command_notices SET dispatch_started_at_ms=1,
                 dispatch_command_id='command';
             INSERT INTO managed_call_notices(completion_id,call_id,parent_session_id,state,
                 dispatch_started_at_ms,dispatch_command_id,created_at_ms,updated_at_ms)
             VALUES ('call-notice:late','late','s','enqueued',9000000000000,'command',1,1),
                    ('call-notice:new','new','s','enqueued',NULL,NULL,1,1);",
        )
        .unwrap();
    assert_eq!(old.store.project_moved_notices("s", 0).await.unwrap(), 7);
    let once = notices(&old.db, "s");
    assert_eq!(
        states(&once),
        [
            "call-notice:late enqueued  ",
            "call-notice:new enqueued  ",
            "call-notice:s-a unknown turn_unconfirmed 0",
            "call-notice:s-b unknown dispatch_unconfirmed ",
            "bg-command-notice:s unknown dispatch_unconfirmed ",
            "session-notice:s-first consumed turn_completed 5",
            "session-notice:s-never-sent enqueued  ",
        ]
    );
    for from in 0..=7 {
        assert_eq!(old.store.project_moved_notices("s", from).await.unwrap(), 7);
        assert_eq!(notices(&old.db, "s"), once, "from {from}");
    }

    let evidence = |cmid: &'static str| old.store.call_notice_echo_outcome("s", cmid);
    assert_eq!(
        evidence("call-notice:s-b").await.unwrap(),
        NoticeEchoEvidence::Unclear
    );
    assert_eq!(
        evidence("call-notice:new").await.unwrap(),
        NoticeEchoEvidence::Absent
    );
    let open = NoticeEchoEvidence::Echoed {
        echo_seq: 0,
        turn_completed: None,
        superseded_by_user_turn: false,
    };
    assert_eq!(evidence("call-notice:s-a").await.unwrap(), open);

    // Even a Machine that returns the prompt does not release an unclear one.
    let release = async |id: &str, stamp| {
        let release = [NoticeClaimRelease {
            completion_id: id.into(),
            expected_stamp: Some(stamp),
            expected_command_id: Some("command".into()),
            expected_worker_epoch: None,
            require_worker_epoch_match: false,
            receipt_key: "teardown:command".into(),
            reconcile_only: false,
        }];
        let store = &old.store;
        let released = store.update_pending_requiring_claim_release("s", &[], &[], &release);
        released.await.unwrap()
    };
    assert!(!release("bg-command-notice:s", 1).await);
    assert_eq!(notices(&old.db, "s"), once);
    // Without a recorded dispatch nothing says that the row is older.
    assert!(!release("call-notice:late", 9_000_000_000_000).await);
    old.db
        .execute_batch(
            "INSERT INTO prompt_dispatches(session_id,cmid,origin,trigger_origin,
                 dispatched_at_ms,dispatch_seq)
             SELECT 's','call-notice:late','{}','{}',9000000000000,max(dispatch_seq)+1
             FROM prompt_dispatches",
        )
        .unwrap();
    assert!(release("call-notice:late", 9_000_000_000_000).await);
}

#[tokio::test]
async fn a_row_that_cannot_be_read_now_is_tried_again() {
    let home = directory();
    let rows = [prompt(0, "call-notice:s-a", &"x".repeat(2_000_000)), end(1)];
    let old = moved(home.path(), &rows).await;
    let before = notices(&old.db, "s");
    let (objects, away) = (home.path().join("objects"), home.path().join("away"));
    std::fs::rename(&objects, &away).unwrap();
    assert!(old.store.project_moved_notices("s", 0).await.is_err());
    assert_eq!(notices(&old.db, "s"), before);
    std::fs::rename(&away, &objects).unwrap();
    assert_eq!(old.store.project_moved_notices("s", 0).await.unwrap(), 2);
    assert_eq!(
        states(&notices(&old.db, "s"))[0],
        "call-notice:s-a consumed turn_completed 0"
    );
}

#[tokio::test]
async fn an_echo_under_another_label_is_not_sent_again() {
    let home = directory();
    let rows = [
        prompt(0, "call-notice:s-a", "a"),
        prompt(1, "session-notice:s", "peer"),
        end(2),
    ];
    let old = moved(home.path(), &rows).await;
    let ledger = Connection::open(home.path().join("home.sqlite3")).unwrap();
    let relabel = |seq: i64, cmid: Option<&str>, at_ms: i64| {
        let update = json!({"sessionUpdate": "prompt_echo"});
        let payload = json!({"kind": "update", "update": update, "cmid": cmid}).to_string();
        let sql = "UPDATE core_transcript_rows SET update_kind='prompt_echo', payload=?,
                       cmid=?, created_at_ms=? WHERE seq=?";
        let changed = ledger.execute(sql, rusqlite::params![payload, cmid, at_ms, seq]);
        assert_eq!(changed.unwrap(), 1);
    };
    relabel(0, Some("call-notice:s-a"), 5);
    relabel(1, Some("session-notice:s"), 5);
    let evidence = old.store.call_notice_echo_outcome("s", "call-notice:s-a");
    assert_eq!(evidence.await.unwrap(), NoticeEchoEvidence::Unclear);
    let echoed = async || {
        let echo = old.store.has_peer_notice_echo("s", "session-notice:s");
        echo.await.unwrap()
    };
    assert!(echoed().await);
}

#[tokio::test]
async fn an_unnamed_row_counts_unless_a_prompt_from_before_the_claim_follows_it() {
    const AT_MS: i64 = 1_000_000;
    let home = directory();
    let rows = [
        prompt(0, "first", "x"),
        prompt(1, "other", "x"),
        prompt(2, "second", "x"),
        end(3),
        prompt(4, "other", "x"),
        end(5),
    ];
    let old = moved(home.path(), &rows).await;
    let ledger = Connection::open(home.path().join("home.sqlite3")).unwrap();
    // The Controller handed over "first", "second", the notice and "third".
    old.db
        .execute_batch(
            r#"DELETE FROM prompt_dispatches WHERE cmid<>'session-notice:s';
               INSERT INTO prompt_dispatches(session_id,cmid,origin,trigger_origin,
                   dispatched_at_ms,dispatch_seq)
               SELECT 's',value,'{}','{}',1,
                   CASE value WHEN 'first' THEN 1 WHEN 'second' THEN 2 ELSE 4 END
               FROM json_each('["first","second","third"]');
               UPDATE prompt_dispatches SET dispatch_seq=3 WHERE cmid='session-notice:s';"#,
        )
        .unwrap();
    let set = |sql: &str, values: &[&dyn rusqlite::ToSql]| {
        assert_eq!(ledger.execute(sql, values).unwrap(), 1);
    };
    let unnamed = |seq: i64, at_ms: i64| {
        set(
            r#"UPDATE core_transcript_rows SET event_kind='turn_over', update_kind=NULL,
                   cmid=NULL, payload='{"kind":"turn_over"}', created_at_ms=? WHERE seq=?"#,
            &[&at_ms, &seq],
        );
    };
    let clear = |seq: i64| {
        set(
            r#"UPDATE core_transcript_rows SET event_kind='turn_end',
                   payload='{"kind":"turn_end","stop_reason":"end_turn"}' WHERE seq=?"#,
            &[&seq],
        );
    };
    let echoed = async |returned: bool| {
        let sql = "UPDATE prompt_dispatches SET dispatched_at_ms=?, undelivered_retired=?
                   WHERE cmid='session-notice:s'";
        old.db
            .execute(sql, rusqlite::params![AT_MS, returned])
            .unwrap();
        let echo = old.store.has_peer_notice_echo("s", "session-notice:s");
        echo.await.unwrap()
    };
    assert!(!echoed(false).await);
    // "second" was handed over before the notice and has its echo behind it.
    unnamed(1, AT_MS - 1);
    assert!(!echoed(false).await);
    // The time says that the echoes changed places.
    unnamed(1, AT_MS + 1);
    assert!(echoed(false).await);
    clear(1);
    assert!(!echoed(false).await);
    // Behind all of them the row counts, however far the clock went back.
    unnamed(4, 0);
    assert!(echoed(false).await);
    // The worker returned the prompt, so it has no echo.
    assert!(!echoed(true).await);
}

#[tokio::test]
async fn a_repeated_dispatch_counts_from_its_last_attempt() {
    const AT_MS: i64 = 1_000_000;
    let home = directory();
    let rows = [end(0), prompt(1, "other", "x"), end(2), end(3)];
    let old = moved(home.path(), &rows).await;
    let ledger = Connection::open(home.path().join("home.sqlite3")).unwrap();
    old.db.execute("DELETE FROM prompt_dispatches", []).unwrap();
    // The first attempt of the notice did not leave the Controller.
    for (cmid, origin, dispatched_at_ms) in [
        ("session-notice:s", "session_notice", AT_MS - 20),
        ("other", "wakeup", AT_MS - 10),
        ("session-notice:s", "session_notice", AT_MS),
    ] {
        let record = PromptDispatchRecord {
            session_id: "s".into(),
            cmid: cmid.into(),
            origin: DeliveryOrigin::cowboy(origin),
            trigger: DeliveryOrigin::cowboy(origin),
            dispatched_at_ms,
            undelivered_retired: false,
            dispatch_seq: 0,
        };
        let recorded = old.store.record_prompt_dispatch_if_compatible(&record);
        assert!(recorded.await.unwrap());
    }
    let unnamed = |seq: i64| {
        let sql = r#"UPDATE core_transcript_rows SET event_kind='turn_over',
                         payload='{"kind":"turn_over"}', created_at_ms=? WHERE seq=?"#;
        let changed = ledger.execute(sql, [AT_MS - 15, seq]);
        assert_eq!(changed.unwrap(), 1);
    };
    let echoed = async || {
        let echo = old.store.has_peer_notice_echo("s", "session-notice:s");
        echo.await.unwrap()
    };
    // From before the last attempt, so not the echo of the notice.
    unnamed(0);
    assert!(!echoed().await);
    // Behind the other prompt it may be.
    unnamed(3);
    assert!(echoed().await);
}

#[tokio::test]
async fn a_row_always_has_a_kind() {
    let home = directory();
    let _old = moved(home.path(), &[end(0)]).await;
    let ledger = Connection::open(home.path().join("home.sqlite3")).unwrap();
    let error = ledger.execute("UPDATE core_transcript_rows SET event_kind=NULL", []);
    assert!(error.unwrap_err().to_string().contains("NOT NULL"));
}

#[tokio::test]
async fn an_unclear_end_does_not_hide_a_later_completed_turn() {
    let home = directory();
    let mut echo = prompt(0, "session-notice:s", "peer");
    let Event::Update { update } = &mut echo.event else {
        unreachable!()
    };
    update["promptOrigin"] = json!({"actor": "cowboy", "source": "session_notice"});
    let old = moved(home.path(), &[echo, end(1), end(2)]).await;
    let ledger = Connection::open(home.path().join("home.sqlite3")).unwrap();
    let consumed = || old.store.startup_notice_consumed("s", "session-notice:s");
    let garble = |seq: i64| {
        let sql = "UPDATE core_transcript_rows SET payload='{' WHERE seq=?";
        assert_eq!(ledger.execute(sql, [seq]).unwrap(), 1);
    };
    garble(1);
    assert!(consumed().await.unwrap());
    garble(2);
    assert!(!consumed().await.unwrap());
    // An unclear echo is no proof: a session goes to the trash by this answer.
    garble(0);
    assert!(!consumed().await.is_ok_and(|consumed| consumed));
}

/// Its actor writes no `prompt_dispatches`; the origin on the echo is the proof.
#[tokio::test]
async fn an_actors_echo_needs_its_origin() {
    let stamped = |seq, cmid: &str, origin: serde_json::Value| {
        let mut echo = prompt(seq, cmid, "notice");
        let Event::Update { update } = &mut echo.event else {
            unreachable!()
        };
        update["promptOrigin"] = origin;
        echo
    };
    let peer = "session-notice:s-never-sent";
    let own = json!({"actor": "cowboy", "source": "session_notice"});
    let person = json!({"actor": "human", "source": "composer"});
    for (echo, state) in [
        (stamped(0, peer, own.clone()), "consumed turn_completed 0"),
        (stamped(0, peer, person), "enqueued  "),
        (prompt(0, peer, "notice"), "enqueued  "),
    ] {
        let home = directory();
        let rows = [echo, end(1), prompt(2, "call-notice:s-a", "a"), end(3)];
        let old = moved(home.path(), &rows).await;
        let peer_state = || {
            let all = notices(&old.db, "s");
            let one = all.iter().find_map(|(state, _)| state.strip_prefix(peer));
            one.unwrap().trim_start().to_owned()
        };
        // While the Hub queues for the session, the missing dispatch counts.
        old.store.project_moved_notices("s", 0).await.unwrap();
        assert_eq!(peer_state(), "enqueued  ");
        for _ in 0..2 {
            assert_eq!(old.store.project_actor_notices("s", 0).await.unwrap(), 4);
            assert_eq!(peer_state(), state);
        }
        let all = notices(&old.db, "s");
        assert_eq!(all[0].0, "call-notice:s-a consumed turn_completed 2");
    }
}

/// Nobody could read the echo at first. When it turns up it counts, but only for
/// a session whose actor sends its notices.
#[tokio::test]
async fn a_late_echo_settles_an_unreadable_one() {
    let home = directory();
    let old = moved(home.path(), &[prompt(0, "call-notice:s-a", "a"), end(1)]).await;
    let lost = (NoticeDeliveryState::Unknown, ECHO_UNREADABLE);
    let settled = old
        .store
        .settle_told_notice("s", "call-notice:s-a", lost, 5);
    assert!(settled.await.unwrap());
    let state = || notices(&old.db, "s")[0].0.clone();
    old.store.project_moved_notices("s", 0).await.unwrap();
    assert_eq!(state(), "call-notice:s-a unknown echo_unreadable ");
    old.store.project_actor_notices("s", 0).await.unwrap();
    assert_eq!(state(), "call-notice:s-a consumed turn_completed 0");
}

/// The turn is over. A readable echo settles the notice, an unreadable one leaves
/// it unconfirmed, and rows that cannot be read decide nothing.
#[tokio::test]
async fn after_the_turn_the_rows_decide() {
    let id = "call-notice:s-a";
    for (named, state) in [
        (true, "call-notice:s-a consumed turn_completed 0"),
        (false, "call-notice:s-a unknown echo_unreadable "),
    ] {
        let home = directory();
        let old = moved(home.path(), &[prompt(0, id, "a"), end(1)]).await;
        let ledger = Connection::open(home.path().join("home.sqlite3")).unwrap();
        if !named {
            // An echo of a kind that this release does not know, without a name.
            let sql = r#"UPDATE core_transcript_rows SET event_kind='turn_over',
                             payload='{"kind":"turn_over"}', cmid=NULL WHERE seq=0"#;
            assert_eq!(ledger.execute(sql, []).unwrap(), 1);
        }
        let shown = || notices(&old.db, "s")[0].0.clone();
        let rename = |from, to| {
            let sql = format!("ALTER TABLE {from} RENAME TO {to}");
            ledger.execute_batch(&sql).unwrap();
        };
        rename("core_transcript_rows", "hidden");
        assert!(old.store.settle_after_turn("s", id, 5).await.is_err());
        assert_eq!(shown(), "call-notice:s-a enqueued  ");
        rename("hidden", "core_transcript_rows");
        for _ in 0..2 {
            old.store.settle_after_turn("s", id, 5).await.unwrap();
            assert_eq!(shown(), state);
        }
    }
}

/// What the main Store has of the notices, as the rules see them.
fn standing(db: &Connection, id: &str) -> Vec<Notice> {
    let mut all = Vec::new();
    for table in TABLES {
        let delivery = if table == "peer_notices" {
            "coalesce(delivery_cmid,completion_id)"
        } else {
            "completion_id"
        };
        let sql = format!(
            "SELECT {delivery},state,echo_seq,reason FROM {table} WHERE parent_session_id=?
             ORDER BY completion_id"
        );
        let mut query = db.prepare(&sql).unwrap();
        let rows = query.query_map([id], |row| {
            Ok(Notice {
                delivery: row.get(0)?,
                state: NoticeDeliveryState::parse(&row.get::<_, String>(1)?).unwrap(),
                echo_seq: row.get(2)?,
                reason: row.get(3)?,
            })
        });
        all.extend(rows.unwrap().map(Result::unwrap));
    }
    all
}

/// Follow the rows from `from` on by the rules alone.
async fn follow(store: &Store, id: &str, from: u64, notices: &mut Vec<Notice>) -> usize {
    let (mut next, mut asked) = (from, 0);
    loop {
        let page = store.notice_steps(id, next).await.unwrap();
        next = page.next;
        let mut known = Answers::new();
        loop {
            let mut after = notices.clone();
            let mut open = Vec::new();
            for step in &page.steps {
                open.extend(project(&mut after, step, &known));
            }
            if open.is_empty() {
                *notices = after;
                break;
            }
            asked += open.len();
            known.extend(store.answer_notice_questions(id, &open).await.unwrap());
        }
        if page.end {
            return asked;
        }
    }
}

/// Notices in any state, echoes with and without an origin, and rows that this
/// release cannot decode: the rules decide what the main Store decides.
#[tokio::test]
async fn the_rules_settle_the_notices_as_the_main_store_does() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    let own = json!({"actor": "cowboy", "source": "session_notice"});
    let (mut reached, mut asked) = (BTreeSet::new(), 0);
    for seed in 0..120 {
        let id = format!("s{seed}");
        old.store.insert_session(&session(&id)).await.unwrap();
        let cmids = enqueue(&old.db, &id);
        let mut rng = StdRng::seed_from_u64(seed);
        let mut events = random_notice_echoes(&mut rng, &id, &cmids);
        for event in &mut events {
            if let Event::Update { update } = &mut event.event
                && rng.gen_bool(0.6)
            {
                update["promptOrigin"] = own.clone();
            }
        }
        let next = HashMap::from([(id.clone(), u64::try_from(events.len()).unwrap())]);
        old.store.upsert_event_batch(&events, &next).await.unwrap();
        let moved = finish(&old.gate, &old.store, &ledger, &id, Handover::default(), 5).await;
        assert!(moved.unwrap().is_some());
        old.db.execute("DELETE FROM events", []).unwrap();
        if seed == 0 {
            let located = old.store.locate_transcripts(home.path().to_owned());
            located.await.unwrap();
        }
        // The batch above settled some; begin again, in any state.
        for table in TABLES {
            let sql = format!("DELETE FROM {table} WHERE parent_session_id=?");
            old.db.execute(&sql, [&id]).unwrap();
        }
        enqueue(&old.db, &id);
        for (state, reason) in [
            ("unknown", "dispatch_unconfirmed"),
            ("unknown", ECHO_UNREADABLE),
            ("unknown", "withdrawn"),
            ("consumed", "result_read"),
        ] {
            let table = TABLES[rng.gen_range(0..TABLES.len())];
            let sql = format!(
                "UPDATE {table} SET state=?,reason=? WHERE completion_id IN
                 (SELECT completion_id FROM {table} WHERE parent_session_id=?
                  ORDER BY random() LIMIT 1)"
            );
            if rng.gen_bool(0.3) {
                old.db.execute(&sql, [state, reason, &id]).unwrap();
            }
        }
        if rng.gen_bool(0.5) {
            let db = Connection::open(home.path().join("home.sqlite3")).unwrap();
            let (seq, named) = (rng.gen_range(0..30), rng.gen_bool(0.5));
            let cmid = named.then(|| cmids[rng.gen_range(0..cmids.len())].clone());
            let sql = r#"UPDATE core_transcript_rows SET event_kind='later',
                             payload='{"kind":"later"}', cmid=? WHERE session_id=? AND seq=?"#;
            db.execute(sql, rusqlite::params![cmid, id, seq]).unwrap();
        }

        let mut notices = standing(&old.db, &id);
        let end = old.store.project_actor_notices(&id, 0).await.unwrap();
        let expected = standing(&old.db, &id);
        asked += follow(&old.store, &id, 0, &mut notices).await;
        assert_eq!(notices, expected, "seed {seed}");
        // A lost position reads rows again and changes nothing.
        follow(&old.store, &id, rng.gen_range(0..end), &mut notices).await;
        assert_eq!(notices, expected, "seed {seed}");
        reached.extend(expected.into_iter().filter_map(|notice| notice.reason));
    }
    assert!(asked > 0);
    for reason in [
        "turn_completed",
        "turn_not_completed",
        "turn_unconfirmed",
        "worker_stopped",
        "superseded_by_user_turn",
        "dispatch_unconfirmed",
        "withdrawn",
    ] {
        assert!(reached.contains(reason), "{reason}: {reached:?}");
    }
}
