//! A fork shows the same beginning, and a context and a fork begin at the same
//! place, whether the parent's rows are in the main Store or in the ledger.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::import::Old;
use super::{directory, open_home};
use crate::actor_ledger::Ledger;
use crate::model::Envelope;
use crate::store::{LineageEdge, LineageHistoryOutcome, Store};
use crate::transcript::import::{Handover, finish};

pub(super) const PARENT: &str = "parent";
/// Reads the rows of the parent through a second hop too.
const FORKS: [(&str, u64); 3] = [("early", 6), ("late", 20), ("grandchild", 9)];
pub(super) const NEXT: u64 = 24;

fn row(seq: u64, event: Value) -> Envelope {
    Envelope {
        session_id: PARENT.into(),
        seq,
        event: serde_json::from_value(event).unwrap(),
        cmid: Some(format!("c{seq}")),
    }
}

fn update(seq: u64, kind: &str, more: Value) -> Envelope {
    let mut body = json!({"sessionUpdate": kind});
    let more = more.as_object().unwrap().clone();
    body.as_object_mut().unwrap().extend(more);
    row(seq, json!({"kind": "update", "update": body}))
}

fn prompt(seq: u64, text: &str, more: Value) -> Envelope {
    let mut body = json!({"content": {"type": "text", "text": text}});
    let more = more.as_object().unwrap().clone();
    body.as_object_mut().unwrap().extend(more);
    update(seq, "user_message_chunk", body)
}

fn answer(seq: u64, id: &str, text: &str) -> Envelope {
    let body = json!({"messageId": id, "content": {"type": "text", "text": text}});
    update(seq, "agent_message_chunk", body)
}

fn end(seq: u64) -> Envelope {
    row(seq, json!({"kind": "turn_end", "stop_reason": "end_turn"}))
}

pub(super) fn rows() -> Vec<Envelope> {
    let steer = |seq, text| {
        let block = json!({"type": "text", "text": text});
        let echo = crate::prompt_origin::steering_echo(&block, "own");
        row(seq, json!({"kind": "update", "update": echo}))
    };
    let machine = json!({"promptOrigin": {"actor": "agent", "source": "session_notice"}});
    vec![
        prompt(0, "first question", json!({})),
        prompt(1, "in two parts", json!({})),
        answer(2, "a", "one"),
        steer(3, "a message into the turn"),
        answer(4, "b", &"large ".repeat(20_000)),
        end(5),
        prompt(6, "a notice", machine),
        answer(7, "c", "to the notice"),
        end(8),
        prompt(9, "/compact", json!({})),
        update(10, "context_rolled_over", json!({"before": 10})),
        prompt(11, "second question", json!({})),
        answer(12, "d", "two"),
        steer(13, "again into the turn"),
        answer(14, "e", "three"),
        end(15),
        prompt(16, "resumed", json!({"autoResumed": true})),
        end(17),
        update(18, "context_cleared", json!({})),
        prompt(19, "third question", json!({})),
        answer(20, "f", "four"),
        prompt(21, "fourth question", json!({})),
        answer(22, "g", "five"),
    ]
}

pub(super) fn edge(fork: &str, before_seq: u64) -> LineageEdge {
    LineageEdge {
        child_session_id: fork.into(),
        hop_order: 1,
        parent_session_id: PARENT.into(),
        parent_is_root: true,
        owner_user_id: String::new(),
        kind: "linked_fork".into(),
        before_seq,
        source_title: "title".into(),
        source_provider: "codex".into(),
        segment_id: None,
        display_detached: false,
        edge_version: 1,
        created_at_ms: 1,
    }
}

async fn fill(old: &Old) {
    let store = &old.store;
    for id in [PARENT, "early", "late", "grandchild"] {
        let meta = crate::store::fixtures::session(id);
        store.insert_session(&meta).await.unwrap();
    }
    let next = HashMap::from([(PARENT.to_owned(), NEXT)]);
    store.upsert_event_batch(&rows(), &next).await.unwrap();
    for (fork, before) in FORKS {
        store
            .upsert_lineage_edge(&edge(fork, before))
            .await
            .unwrap();
    }
}

/// Every answer, or its error.
async fn answers(store: &Store) -> Vec<Result<String, String>> {
    let mut all = Vec::new();
    macro_rules! ask {
        ($answer:expr) => {
            all.push(match $answer.await {
                Ok(answer) => Ok(format!("{answer:?}")),
                Err(error) => Err(format!("{error:#}")),
            })
        };
    }
    for (fork, before) in FORKS {
        let edge = store.lineage_edge(fork).await.unwrap().unwrap();
        assert_eq!(edge.before_seq, before);
        for (cursor, size) in [(u64::MAX, 100), (u64::MAX, 3), (5, 2), (1, 1)] {
            ask!(store.lineage_history_page(&edge, cursor, size));
            ask!(store.lineage_history_page_checked(fork, PARENT, None, None, cursor, size));
        }
        for (cursor, limit) in [(None, 64), (None, 1), (Some(11), 1), (Some(0), 5)] {
            ask!(store.lineage_question_pages(&edge, cursor, limit));
        }
        for root in 0..NEXT {
            ask!(store.lineage_question_page_at(&edge, root, None));
        }
        ask!(store.lineage_question_page_at(&edge, 0, Some(4)));
        ask!(store.lineage_is_readable(&edge));
    }
    for id in ["a", "b", "c", "d", "e", "f", "g", "absent"] {
        ask!(store.find_message_turn_before_seq(PARENT, id));
    }
    for before in [0, 5, 10, 12, 19, NEXT] {
        ask!(store.context_opening_prompts(PARENT, before));
    }
    ask!(store.latest_context_rollover(PARENT));
    ask!(store.latest_context_clear_seq(PARENT));
    all
}

#[tokio::test]
async fn a_fork_of_a_moved_session_shows_the_same_beginning() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    fill(&old).await;
    let before = answers(&old.store).await;
    assert!(before.iter().all(Result::is_ok), "{before:?}");
    // The answers have something to compare.
    let late = old.store.lineage_edge("late").await.unwrap().unwrap();
    let questions = old.store.lineage_question_pages(&late, None, 64).await;
    let roots: Vec<_> = questions.unwrap().0.iter().map(|page| page.id).collect();
    assert_eq!(roots, [0, 11, 19]);
    let turn = async |id| {
        let turn = old.store.find_message_turn_before_seq(PARENT, id).await;
        turn.unwrap()
    };
    assert_eq!((turn("f").await, turn("g").await), (Some(21), Some(NEXT)));
    assert_eq!((turn("e").await, turn("absent").await), (None, None));

    let moved = finish(
        &old.gate,
        &old.store,
        &ledger,
        PARENT,
        Handover::default(),
        5,
    )
    .await;
    assert!(moved.unwrap().is_some());
    // Without the ledger there is no answer, and never one from the old rows.
    for (at, answer) in answers(&old.store).await.into_iter().enumerate() {
        match answer {
            Ok(answer) => assert_eq!(Ok(&answer), before[at].as_ref(), "{at}"),
            Err(error) => assert!(error.contains("transcript_unavailable"), "{at}: {error}"),
        }
    }
    let read = old.store.lineage_history_page(&late, u64::MAX, 5).await;
    assert!(read.is_err());

    old.db.execute("DELETE FROM events", []).unwrap();
    old.store
        .locate_transcripts(home.path().to_owned())
        .await
        .unwrap();
    for (at, answer) in answers(&old.store).await.into_iter().enumerate() {
        assert_eq!(answer, before[at], "{at}");
    }

    // A fork that the ledger holds no rows for gets an error, no empty page.
    let stranger = edge("stranger", 5);
    let read = old.store.lineage_history_page(&stranger, u64::MAX, 5).await;
    assert!(read.unwrap_err().to_string().contains("reads no rows"));
    // An edge that changed is told, also when the rows are elsewhere.
    let changed =
        old.store
            .lineage_history_page_checked("late", PARENT, None, Some(7), u64::MAX, 5);
    assert!(matches!(
        changed.await.unwrap(),
        LineageHistoryOutcome::VersionConflict { current_version: 1 }
    ));
    // A running turn has no end yet.
    old.db
        .execute("UPDATE sessions SET status='busy' WHERE id='parent'", [])
        .unwrap();
    assert_eq!(turn("g").await, None);
}

/// Claude sessions stay in the main Store, and many are forks of Antigravity
/// sessions. Those can move below them.
#[tokio::test]
async fn a_claude_fork_shows_the_beginning_of_a_moved_antigravity_session() {
    let old = Old::new().await;
    let home = directory();
    let ledger = Ledger::start(open_home(home.path()));
    fill(&old).await;
    let providers = "UPDATE sessions SET provider='claude-code';
         UPDATE session_agents SET provider='claude-code';
         UPDATE sessions SET provider='antigravity' WHERE id='parent';
         UPDATE session_agents SET provider='antigravity' WHERE session_id='parent'";
    old.db.execute_batch(providers).unwrap();
    old.store
        .locate_transcripts(home.path().to_owned())
        .await
        .unwrap();
    let before = answers(&old.store).await;
    assert!(before.iter().all(Result::is_ok), "{before:?}");
    let forks = "SELECT group_concat(id || status || next_seq || coalesce(agent_session_id,'')
         || updated_at_ms) FROM sessions WHERE provider='claude-code'";
    let forks = || -> String { old.db.query_row(forks, [], |row| row.get(0)).unwrap() };
    let unchanged = forks();

    let gate = old.gate.clone().moving(&["antigravity"]);
    let there = async |id| finish(&gate, &old.store, &ledger, id, Handover::default(), 5).await;
    assert!(there(PARENT).await.unwrap().is_some());
    for (fork, _) in FORKS {
        assert!(!matches!(there(fork).await, Ok(Some(_))), "{fork} stays");
    }
    old.db
        .execute("DELETE FROM events WHERE session_id='parent'", [])
        .unwrap();
    assert_eq!(answers(&old.store).await, before);
    assert_eq!(forks(), unchanged);
}
