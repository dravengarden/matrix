//! The pure reducer against the original one, and its serialized and hydrated
//! forms against the live state.

use std::collections::BTreeMap;

use rand::{Rng, SeedableRng, rngs::StdRng, seq::SliceRandom};
use serde_json::{Value, json};

use super::EventReducer;
use super::blocks::{HydrationError, Input, OpenBlocks, OpenKind, RowChange};
use crate::agent_model::{Event, Status};
use crate::model::Envelope;
use crate::transcript_anchors::{WIDGET_PREFIX, anchor_key};

pub mod generator;
mod legacy_oracle;

use generator::random_event;

const CASES: u64 = 2_000;

fn json_row(row: Option<&Envelope>) -> Value {
    serde_json::to_value(row).expect("row")
}

fn is_widget(event: &Event) -> bool {
    matches!(event, Event::Update { update }
        if anchor_key(update).is_some_and(|key| key.starts_with(WIDGET_PREFIX)))
}

/// Rows as the durable stream keeps them: the last write of a sequence wins.
type Rows = BTreeMap<u64, Value>;

#[test]
fn the_pure_reducer_writes_the_same_rows_as_the_original() {
    let mut events = 0u64;
    let (mut widget_rows, mut widget_replaced) = (0u64, 0u64);
    for seed in 0..CASES {
        let mut rng = StdRng::seed_from_u64(seed);
        // A tiny index makes anchor eviction part of the comparison; a larger
        // one lets most snapshots find their row.
        let capacity = *[1, 2, 3, 5, 16, 64, 64, 64].choose(&mut rng).unwrap();
        let mut old = legacy_oracle::EventReducer::with_anchor_capacity(capacity);
        let mut new = EventReducer::with_anchor_capacity(capacity);
        for seq in 1..=rng.gen_range(1..160u64) {
            let session = if rng.gen_bool(0.8) { "a" } else { "b" };
            match rng.gen_range(0..40) {
                0 => {
                    let floor = rng.gen_range(0..=seq);
                    old.set_freeze_floor(session, floor);
                    new.set_freeze_floor(session, floor);
                }
                1 => {
                    old.clear_session(session);
                    new.clear_session(session);
                }
                2 => {
                    let anchor = rng.gen_range(0..=seq);
                    let key = *["subagent:c0", "widget:w0"].choose(&mut rng).unwrap();
                    old.adopt_anchor(session, key, anchor);
                    new.adopt_anchor(session, key, anchor);
                }
                3 => {
                    let key = *["subagent:c1", "widget:w1"].choose(&mut rng).unwrap();
                    old.forget_anchor(session, key);
                    new.forget_anchor(session, key);
                }
                _ => {
                    let envelope = Envelope {
                        session_id: session.to_owned(),
                        seq,
                        event: random_event(&mut rng),
                        cmid: rng.gen_bool(0.1).then(|| format!("c-{seq}")),
                    };
                    events += 1;
                    let widget = is_widget(&envelope.event);
                    let expected = old.reduce(envelope.clone());
                    if widget {
                        widget_rows += 1;
                        widget_replaced +=
                            u64::from(expected.as_ref().is_some_and(|row| row.seq < seq));
                    }
                    assert_eq!(
                        json_row(expected.as_ref()),
                        json_row(new.reduce(envelope).as_ref()),
                        "seed {seed} seq {seq}"
                    );
                }
            }
            assert_eq!(old.freeze_floor(session), new.freeze_floor(session));
            for key in [
                "subagent:c0",
                "subagent:c1",
                "call:k0",
                "widget:w0",
                "widget:w1",
                "widget:",
            ] {
                assert_eq!(
                    old.knows_anchor(session, key),
                    new.knows_anchor(session, key),
                    "seed {seed} seq {seq} {key}"
                );
            }
        }
    }
    println!("{events} events, {widget_rows} widget rows, {widget_replaced} replaced in place");
    assert!(events > 50_000, "only {events} events were compared");
    assert!(widget_rows > 6_000, "only {widget_rows} widget rows");
    assert!(widget_replaced > 2_000, "only {widget_replaced} replaced");
}

/// `closed` and `row` alone carry every row: a writer that ignores open rows
/// until they close ends with the rows of one that writes on every event.
#[test]
fn closing_rows_carry_their_final_content() {
    for seed in 0..CASES {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut blocks = OpenBlocks::default();
        let mut anchors = BTreeMap::<String, u64>::new();
        let mut eager = Rows::new();
        let mut lazy = Rows::new();
        for seq in 1..=rng.gen_range(1..80u64) {
            let step = if rng.gen_bool(0.03) {
                blocks.step(Input::Freeze {
                    before_seq: rng.gen_range(0..=seq),
                })
            } else {
                let event = random_event(&mut rng);
                let anchor = match &event {
                    Event::Update { update } => crate::transcript_anchors::anchor_key(update)
                        .and_then(|key| anchors.get(&key).copied()),
                    _ => None,
                };
                let envelope = Envelope {
                    session_id: "s".to_owned(),
                    seq,
                    event,
                    cmid: None,
                };
                blocks.step(Input::Event { envelope, anchor })
            };
            if let Some(placed) = step.placed {
                anchors.insert(placed.key, placed.seq);
            }
            for row in &step.closed {
                let content = json_row(Some(row));
                assert_eq!(eager.get(&row.seq), Some(&content), "seed {seed} seq {seq}");
                lazy.insert(row.seq, content);
            }
            if let RowChange::Settled(row) = &step.row {
                assert!(step.closed.iter().all(|closed| closed.seq != row.seq));
                lazy.insert(row.seq, json_row(Some(row)));
            }
            if let Some(row) = blocks.canonical(step.row) {
                eager.insert(row.seq, json_row(Some(&row)));
            }
        }
        for (_, row) in blocks.open_rows() {
            lazy.insert(row.seq, json_row(Some(row)));
        }
        assert_eq!(eager, lazy, "seed {seed}");
    }
}

#[test]
fn serialized_and_hydrated_states_continue_like_the_live_one() {
    for seed in 0..CASES {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut live = OpenBlocks::default();
        for seq in 1..=60 {
            let input = Input::Event {
                envelope: Envelope {
                    session_id: "s".to_owned(),
                    seq,
                    event: random_event(&mut rng),
                    cmid: None,
                },
                anchor: None,
            };
            let mut restored: OpenBlocks =
                serde_json::from_str(&serde_json::to_string(&live).unwrap()).unwrap();
            let open = live.open_rows().map(|(kind, row)| (kind, row.clone()));
            let mut hydrated = OpenBlocks::hydrate(live.freeze_floor(), open).unwrap();
            let rows = [&mut live, &mut restored, &mut hydrated].map(|blocks| {
                let step = blocks.step(input.clone());
                let closed: Vec<_> = step.closed.iter().map(|row| json_row(Some(row))).collect();
                (closed, json_row(blocks.canonical(step.row).as_ref()))
            });
            assert_eq!(rows[0], rows[1], "seed {seed} seq {seq}");
            assert_eq!(rows[0], rows[2], "seed {seed} seq {seq}");
        }
    }
}

fn envelope(seq: u64, update: Value) -> Envelope {
    Envelope {
        session_id: "s".to_owned(),
        seq,
        event: Event::Update { update },
        cmid: None,
    }
}

#[test]
fn hydration_refuses_rows_that_are_not_open_blocks() {
    let text = envelope(
        1,
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"a"}}),
    );
    let tool = envelope(2, json!({"sessionUpdate":"tool_call","toolCallId":"t"}));
    let ended = Envelope {
        event: Event::Lifecycle {
            status: Status::Running,
            detail: None,
        },
        ..text.clone()
    };
    for (kind, row) in [
        (OpenKind::Text, tool.clone()),
        (OpenKind::Tool, text.clone()),
        (OpenKind::Text, ended),
    ] {
        assert!(matches!(
            OpenBlocks::hydrate(0, [(kind, row)]),
            Err(HydrationError::WrongContent { .. })
        ));
    }
    for (kind, row) in [(OpenKind::Text, text), (OpenKind::Tool, tool)] {
        assert!(matches!(
            OpenBlocks::hydrate(0, [(kind, row.clone()), (kind, row)]),
            Err(HydrationError::Duplicate { .. })
        ));
    }
}
