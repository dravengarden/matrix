//! The anchors of moved sessions, and which sessions may move at all.

use rusqlite::params;
use serde_json::{Value, json};

use super::import::{Old, small};
use super::{directory, open_home};
use crate::actor_ledger::Ledger;
use crate::store::Store;
use crate::store::fixtures::{session, try_advance_agent};
use crate::store::transcript_source::MOVABLE;
use crate::transcript::import::{Handover, check_rows, copy, finish};
use crate::transcript_anchors::{CALL_ANCHOR_UPDATE, SUBAGENT_UPDATE, anchor_key};

fn call(id: &str) -> Value {
    json!({"sessionUpdate": CALL_ANCHOR_UPDATE, "callId": id})
}

fn child(id: &str, state: &str) -> Value {
    json!({"sessionUpdate": SUBAGENT_UPDATE, "sessionId": id, "state": state, "observedSeq": 3})
}

/// Rows with their anchors, as the store writer leaves them.
fn rows(old: &Old, id: &str, updates: &[Value]) {
    for (seq, update) in updates.iter().enumerate() {
        let seq = i64::try_from(seq).unwrap();
        let at_ms = 1_000 + 10 * seq + i64::try_from(id.len()).unwrap();
        let payload = json!({"kind": "update", "update": update}).to_string();
        old.db
            .execute(
                "INSERT INTO events(session_id,seq,ts_ms,payload) VALUES(?,?,?,?)",
                params![id, seq, at_ms, payload],
            )
            .unwrap();
        old.db
            .execute(
                "INSERT INTO transcript_anchors(session_id,anchor_key,seq,created_at_ms,agent_no)
                 VALUES(?,?,?,?,1)",
                params![id, anchor_key(update).unwrap(), seq, at_ms],
            )
            .unwrap();
    }
    let next = i64::try_from(updates.len()).unwrap();
    old.db
        .execute(
            "UPDATE sessions SET next_seq=? WHERE id=?",
            params![next, id],
        )
        .unwrap();
}

/// Every answer about anchors, over all sessions and about each one.
async fn answers(store: &Store) -> Vec<String> {
    let mut said = Vec::new();
    for limit in [1, 3, 100] {
        said.push(format!(
            "{:?}",
            store.recent_transcript_anchors(limit).await.unwrap()
        ));
        said.push(format!(
            "{:?}",
            store.recent_subagent_snapshots(limit).await.unwrap()
        ));
    }
    for id in ["main", "moving"] {
        for key in ["call:one", "call:gone", "subagent:a", "subagent:none"] {
            let seq = store.transcript_anchor(id, key).await.unwrap();
            said.push(format!("{id} {key} {seq:?}"));
        }
        let all = store.subagent_anchor_rows(id, |_| true).await.unwrap();
        let some = store.subagent_anchor_rows(id, |row| row.anchor_seq > 1);
        let some = some.await.unwrap();
        let named = ["b".to_owned(), "none".to_owned()];
        let named = store.subagent_anchor_rows_for(id, &named).await.unwrap();
        said.push(format!("{id} {all:?} {some:?} {named:?}"));
    }
    said
}

#[tokio::test]
async fn anchors_are_the_same_after_a_move() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    for id in ["main", "moving"] {
        old.store.insert_session(&session(id)).await.unwrap();
        let updates = [
            call("one"),
            child("a", "running"),
            child("b", "idle"),
            call("two"),
        ];
        rows(&old, id, &updates);
        let scanned = old.store.backfill_subagent_anchors(id).await.unwrap();
        assert_eq!(scanned, Some(0));
    }
    let before = answers(&old.store).await;
    let gate = &old.gate;
    let moved = finish(gate, &old.store, &ledger, "moving", Handover::default(), 5).await;
    assert!(moved.unwrap().is_some());

    // Without the ledger only the moved session is missing.
    let recent = old.store.recent_transcript_anchors(100).await.unwrap();
    assert_eq!(recent.len(), 4);
    assert!(recent.iter().all(|anchor| anchor.session_id == "main"));
    let error = old.store.transcript_anchor("moving", "call:one").await;
    assert!(format!("{:#}", error.unwrap_err()).contains("transcript_unavailable"));

    let located = old.store.locate_transcripts(home.path().to_owned());
    located.await.unwrap();
    assert_eq!(answers(&old.store).await, before);
    // The old rows no longer matter.
    old.db
        .execute_batch(
            "DELETE FROM transcript_anchors WHERE session_id='moving';
             INSERT INTO transcript_anchors(session_id,anchor_key,seq,created_at_ms,agent_no)
             VALUES('moving','call:one',3,9999,1),('moving','call:gone',3,9999,1);",
        )
        .unwrap();
    assert_eq!(answers(&old.store).await, before);
    // Nothing scans them either.
    let scanned = old.store.backfill_subagent_anchors("moving").await.unwrap();
    assert_eq!(scanned, None);
}

#[tokio::test]
async fn a_call_without_a_row_is_found_wherever_its_parent_is() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    for id in ["main", "moving"] {
        old.store.insert_session(&session(id)).await.unwrap();
        rows(
            &old,
            id,
            &[call(&format!("{id}-1")), call(&format!("{id}-3"))],
        );
    }
    for (id, number) in (1..=4).flat_map(|number| [("main", number), ("moving", number)]) {
        old.db
            .execute(
                "INSERT INTO managed_agent_calls(call_id,parent_session_id,request_id,
                     request_document,child_session_id,state,revision,document,document_sha256)
                 VALUES(?1,?2,?1,'{}',?1,'completed',1,'{}','')",
                params![format!("{id}-{number}"), id],
            )
            .unwrap();
    }
    let missing = async |limit| {
        let missing = old.store.calls_missing_anchor(0, limit).await.unwrap();
        missing
            .into_iter()
            .map(|(_, call)| call)
            .collect::<Vec<_>>()
    };
    let expected = ["main-2", "moving-2", "main-4", "moving-4"];
    let moved = async || {
        let moved = finish(
            &old.gate,
            &old.store,
            &ledger,
            "moving",
            Handover::default(),
            5,
        );
        assert!(moved.await.unwrap().is_some());
    };
    for after_the_move in [false, true] {
        if after_the_move {
            moved().await;
            // Unknown is not missing: a second row would stay.
            assert_eq!(missing(9).await, ["main-2", "main-4"]);
            let located = old.store.locate_transcripts(home.path().to_owned());
            located.await.unwrap();
            old.db
                .execute(
                    "DELETE FROM transcript_anchors WHERE session_id='moving'",
                    [],
                )
                .unwrap();
        }
        for limit in 0..=5 {
            let found = missing(limit).await;
            assert_eq!(found, expected[..limit.min(4)], "{limit}");
        }
    }
}

/// The list of this release. A longer one is a decision of the owner for
/// everything that uses Anthropic accounts.
#[tokio::test]
async fn only_the_listed_providers_move() {
    assert_eq!(MOVABLE, ["codex", "antigravity"]);
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    let others = [
        "claude-code",
        "matrix-pi-anthropic",
        "claude-deepseek",
        "matrix-pi-openai",
        "new-one",
    ];
    let listed = ["codex", "antigravity", "codex-was-antigravity"];
    for id in listed {
        small(&old, id).await;
    }
    for set in [
        "UPDATE sessions SET provider=id WHERE id='antigravity'",
        "UPDATE session_agents SET provider='antigravity' WHERE session_id LIKE '%antigravity'",
    ] {
        assert!(old.db.execute(set, []).unwrap() > 0);
    }
    for provider in others {
        small(&old, provider).await;
        let earlier = format!("was-{provider}");
        small(&old, &earlier).await;
        for (sql, id) in [
            ("UPDATE sessions SET provider=? WHERE id=?", provider),
            (
                "UPDATE session_agents SET provider=? WHERE session_id=?",
                &earlier,
            ),
        ] {
            assert_eq!(old.db.execute(sql, [provider, id]).unwrap(), 1);
        }
        for id in [provider, &earlier] {
            let refused = copy(&old.gate, &old.store, &ledger, id).await.unwrap_err();
            assert!(refused.to_string().contains("transcript_stays"), "{id}");
        }
    }
    for one in old.store.transcript_candidates().await.unwrap() {
        let ready = listed.contains(&one.session_id.as_str());
        assert_eq!(one.reasons.is_empty(), ready, "{one:?}");
        assert_eq!(one.reasons.contains(&"provider"), !ready);
        assert_eq!(one.rows, 4);
    }
}

#[tokio::test]
async fn the_check_names_what_stands_against_a_move() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    for id in [
        "ready",
        "moved",
        "forking",
        "clearing",
        "advancing",
        "damaged",
    ] {
        small(&old, id).await;
    }
    let moved = finish(
        &old.gate,
        &old.store,
        &ledger,
        "moved",
        Handover::default(),
        5,
    )
    .await;
    moved.unwrap();
    old.db
        .execute_batch(
            "INSERT INTO session_duplicate_receipts(owner_user_id,source_session_id,operation_id,
                 fingerprint,destination_session_id,state,created_at_ms,updated_at_ms)
             VALUES('o','forking','1','f','d','reserved',0,0),('o','ready','1','f','d','ready',0,0);
             INSERT INTO settings(key,value,updated_at_ms)
             VALUES('transcript_ledger:clear:clearing','1',0);
             INSERT INTO session_agent_advances(session_id,operation_id,from_agent,to_agent,phase,
                 created_at_ms,updated_at_ms)
             VALUES('advancing','1','{}','{}','stop_requested',0,0),
                   ('ready','1','{}','{}','committed',0,0);
             UPDATE events SET payload='{\"kind\":\"new\"}' WHERE session_id='damaged' AND seq=1;",
        )
        .unwrap();
    let all = old.store.transcript_candidates().await.unwrap();
    let reasons = all
        .iter()
        .map(|one| (one.session_id.as_str(), one.reasons.as_slice()));
    let expected: [(&str, &[&str]); 6] = [
        ("advancing", &["advance_pending"]),
        ("clearing", &["clear_pending"]),
        ("damaged", &[]),
        ("forking", &["fork_pending"]),
        ("moved", &["moved"]),
        ("ready", &[]),
    ];
    assert_eq!(reasons.collect::<Vec<_>>(), expected);
    for id in ["forking", "advancing"] {
        let moved = finish(&old.gate, &old.store, &ledger, id, Handover::default(), 5).await;
        assert!(moved.is_err(), "{id}");
    }
    check_rows(&old.store, "ready").await.unwrap();
    let damaged = check_rows(&old.store, "damaged").await.unwrap_err();
    assert!(damaged.to_string().contains("event of row 1"));
}

#[tokio::test]
async fn a_moved_session_keeps_its_agent() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    for id in ["main", "moved"] {
        small(&old, id).await;
    }
    let moved = finish(
        &old.gate,
        &old.store,
        &ledger,
        "moved",
        Handover::default(),
        5,
    )
    .await;
    moved.unwrap();
    let next = "SELECT next_seq FROM sessions WHERE id='moved'";
    let next = || {
        old.db
            .query_row(next, [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    let before = next();
    try_advance_agent(&old.store, "main", 2, "codex", "default", None)
        .await
        .unwrap();
    let refused = try_advance_agent(&old.store, "moved", 2, "codex", "default", None).await;
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("transcript_in_ledger")
    );
    assert_eq!(next(), before);
}
