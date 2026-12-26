use matrix_session_rules::attention::*;
use proptest::prelude::*;
use serde_json::{Value, json};

use matrix_session_rules::{Now, Rules, settled, snapshot};

const NOW: Now = Now::from_unix_ms(0);

fn apply(state: &mut State, command: Command) -> bool {
    let outcome = settled(Attention::decide(state, command, NOW));
    *state = outcome.state;
    !outcome.events.is_empty()
}

fn ask(state: &mut State, id: &str, tool_call: Value) -> bool {
    apply(state, Command::request(id, &tool_call, &json!([])))
}

fn finish(state: &mut State, update: Value) -> bool {
    apply(state, Command::from_update(&update).unwrap())
}

fn counts(state: &State) -> (usize, usize, usize) {
    let summary = state.summary();
    (summary.approvals, summary.questions, summary.other)
}

#[test]
fn session_attention_resolves_once_and_allows_reused_ids() {
    let mut state = State::default();
    ask(&mut state, "1", json!({"title":"Shell"}));
    assert!(ask(&mut state, "1", json!({"title":"Shell"})));
    assert_eq!(counts(&state), (1, 0, 0));
    assert!(apply(&mut state, Command::Resolve { id: "1".into() }));
    assert!(!apply(&mut state, Command::Resolve { id: "1".into() }));
    assert_eq!(counts(&state), (0, 0, 0));
    ask(&mut state, "1", json!({"title":"Shell"}));
    assert_eq!(counts(&state), (1, 0, 0));
}

#[test]
fn session_attention_retains_child_questions_until_answer_or_worker_exit() {
    let mut state = State::default();
    ask(&mut state, "parent", json!({}));
    ask(
        &mut state,
        "child",
        json!({"_cowboy":{"subagent":{},"elicitation":{"mode":"form"}}}),
    );
    apply(&mut state, Command::TurnEnded);
    assert_eq!(counts(&state), (0, 1, 0));
    apply(&mut state, Command::AllGone);
    assert_eq!(counts(&state), (0, 0, 0));
}

#[test]
fn session_attention_parent_tool_completion_keeps_child_form() {
    let mut state = State::default();
    for (id, child) in [("child-q", "child-1"), ("child-q2", "child-2")] {
        ask(
            &mut state,
            id,
            json!({
                "toolCallId": "call_1",
                "_cowboy": {
                    "subagent": {"sessionId": child, "title": "Helper"},
                    "elicitation": {"mode": "form"}
                }
            }),
        );
    }
    ask(
        &mut state,
        "parent-p",
        json!({"toolCallId": "call_1", "title": "Parent tool"}),
    );
    assert_eq!(counts(&state), (1, 2, 0));
    // Parent tool completion with the same session-local toolCallId clears
    // only the parent's request and keeps both child forms pending.
    finish(
        &mut state,
        json!({"sessionUpdate":"tool_call_update","toolCallId":"call_1","status":"completed"}),
    );
    assert_eq!(counts(&state), (0, 2, 0));
    // A child-scoped completion clears only that matching child.
    finish(
        &mut state,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_1",
            "status": "completed",
            "_cowboy": {"subagent": {"sessionId": "child-1"}}
        }),
    );
    assert_eq!(counts(&state), (0, 1, 0));
    // A child completion that does not name its agent settles nothing.
    finish(
        &mut state,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_1",
            "status": "failed",
            "_cowboy": {"subagent": {}}
        }),
    );
    assert_eq!(counts(&state), (0, 1, 0));
}

#[test]
fn session_attention_tool_completion_and_native_reconciliation() {
    let mut state = State::default();
    ask(
        &mut state,
        "q",
        json!({"toolCallId":"t", "rawInput":{"question":"Which?", "options":[]}}),
    );
    apply(
        &mut state,
        Command::Reconcile {
            ids: vec!["q".into(), "outside-tail".into()],
        },
    );
    assert_eq!(counts(&state), (0, 1, 1));
    finish(
        &mut state,
        json!({"sessionUpdate":"tool_call_update","toolCallId":"t","status":"completed"}),
    );
    assert_eq!(state.summary().questions, 0);
    apply(&mut state, Command::Reconcile { ids: vec![] });
    assert_eq!(counts(&state), (0, 0, 0));
}

#[test]
fn only_a_finished_tool_call_is_a_command() {
    for update in [
        json!({"sessionUpdate":"tool_call_update","toolCallId":"t","status":"in_progress"}),
        json!({"sessionUpdate":"tool_call","toolCallId":"t","status":"completed"}),
        json!({"sessionUpdate":"tool_call_update","status":"completed"}),
    ] {
        assert_eq!(Command::from_update(&update), None);
    }
}

#[test]
fn delegated_input_metadata_is_bounded() {
    let mut state = State::default();
    for n in 0..10 {
        ask(
            &mut state,
            &n.to_string(),
            json!({"title":format!("Request {n}")}),
        );
    }
    assert_eq!(state.summary().approvals, 10);
    assert_eq!(state.inputs().count(), MAX_CACHED_INPUTS);
    assert_eq!(state.inputs().next().unwrap().0, "2");
    // An oversized *replacement* must not inherit the earlier metadata.
    ask(
        &mut state,
        "9",
        json!({
            "_cowboy":{"elicitation":{"mode":"form","message":"x".repeat(MAX_INPUT_BYTES)}}
        }),
    );
    assert!(state.contains("9") && state.input("9").is_none());
    assert!(state.inputs().all(|(id, data)| {
        serde_json::to_vec(data).unwrap().len() + id.len() <= MAX_INPUT_BYTES
    }));
    apply(&mut state, Command::Reconcile { ids: vec![] });
    assert!(state.inputs().next().is_none());
}

#[test]
fn delegated_input_summary_limits_unicode_and_newlines() {
    let metadata = describe(
        &json!({"title":format!("{}\nother", "界".repeat(150)),
            "rawInput":{"command":format!("{}\rdiscard", "🚀".repeat(200))}}),
        &json!([]),
        false,
    );
    let summary = metadata["summary"].as_str().unwrap();
    assert_eq!(summary.chars().count(), 240);
    assert_eq!(summary.lines().count(), 2);
    assert!(!summary.contains("other") && !summary.contains("discard"));
    assert!(summary.lines().nth(1).unwrap().starts_with("command: "));
}

fn id() -> impl Strategy<Value = String> {
    (0..12u8).prop_map(|n| n.to_string())
}

fn command() -> impl Strategy<Value = Command> {
    let subagent = || proptest::option::of((0..2u8).prop_map(|n| format!("agent-{n}")));
    let tool = || (0..3u8).prop_map(|n| format!("tool-{n}"));
    prop_oneof![
        4 => (id(), any::<bool>(), subagent(), any::<bool>(), proptest::option::of(tool())).prop_map(
            |(id, question, subagent_id, named_child, tool)| Command::Request {
                input: Some(json!({"title": id.clone()})),
                id,
                question,
                child: subagent_id.is_some() || named_child,
                subagent_id,
                tool,
            }
        ),
        2 => id().prop_map(|id| Command::Resolve { id }),
        2 => (tool(), any::<bool>(), subagent()).prop_map(|(tool, child, subagent_id)| {
            Command::ToolFinished { tool, child, subagent_id }
        }),
        1 => Just(Command::TurnEnded),
        1 => Just(Command::AllGone),
        1 => proptest::collection::vec(id(), 0..6).prop_map(|ids| Command::Reconcile { ids }),
    ]
}

proptest! {
    /// Everything except a new request may arrive twice (two devices answer, a
    /// worker restates its snapshot): the repeat changes nothing and says so.
    #[test]
    fn repeating_a_command_changes_nothing(
        history in proptest::collection::vec(command(), 0..24),
        repeated in command(),
    ) {
        let mut state = State::default();
        for command in history {
            apply(&mut state, command);
        }
        apply(&mut state, repeated.clone());
        let before = state.clone();
        let announced = apply(&mut state, repeated.clone());
        prop_assert_eq!(&state, &before);
        prop_assert_eq!(announced, matches!(repeated, Command::Request { .. }));
    }

    /// The cache never outlives its request, stays bounded, and every state
    /// survives a store round trip.
    #[test]
    fn the_input_cache_follows_the_live_requests(
        history in proptest::collection::vec(command(), 0..40),
    ) {
        let mut state = State::default();
        for command in history {
            let before = state.clone();
            let announced = apply(&mut state, command);
            prop_assert!(announced || state == before);
            prop_assert!(state.inputs().count() <= MAX_CACHED_INPUTS);
            prop_assert!(state.inputs().all(|(id, _)| state.contains(id)));
            let summary = state.summary();
            prop_assert_eq!(
                summary.approvals + summary.questions + summary.other,
                state.requests().count()
            );
            let stored = snapshot::encode::<Attention>(&state).unwrap();
            prop_assert_eq!(&snapshot::decode::<Attention>(&stored).unwrap(), &state);
        }
    }

    /// A worker's report is the last word: only its ids remain, and the kind
    /// and details of those already known are kept.
    #[test]
    fn a_reconciliation_leaves_exactly_the_reported_requests(
        history in proptest::collection::vec(command(), 0..24),
        ids in proptest::collection::vec(id(), 0..6),
    ) {
        let mut state = State::default();
        for command in history {
            apply(&mut state, command);
        }
        let before = state.clone();
        apply(&mut state, Command::Reconcile { ids: ids.clone() });
        let mut live: Vec<_> = state.requests().map(|(id, _)| id.to_owned()).collect();
        let mut expected = ids;
        expected.sort();
        expected.dedup();
        live.sort();
        prop_assert_eq!(&live, &expected);
        let request = |state: &State, id: &str| serde_json::to_value(state).unwrap()["requests"][id].take();
        for id in &expected {
            if before.contains(id) {
                prop_assert_eq!(request(&state, id), request(&before, id));
                prop_assert_eq!(state.input(id), before.input(id));
            }
        }
    }
}

#[test]
fn a_snapshot_names_its_family_version_and_limit() {
    let stored = snapshot::encode::<Attention>(&State::default()).unwrap();
    let mut value: Value = serde_json::from_slice(&stored).unwrap();
    value["version"] = json!(2);
    assert_eq!(
        snapshot::decode::<Attention>(&serde_json::to_vec(&value).unwrap()),
        Err(snapshot::SnapshotError::UnknownVersion { found: 2 })
    );
    value["family"] = json!("fork");
    assert!(matches!(
        snapshot::decode::<Attention>(&serde_json::to_vec(&value).unwrap()),
        Err(snapshot::SnapshotError::WrongFamily { .. })
    ));
    let mut state = State::default();
    let ids = (0..snapshot::MAX_BYTES / 10)
        .map(|n| format!("{n:09}"))
        .collect();
    apply(&mut state, Command::Reconcile { ids });
    assert!(matches!(
        snapshot::encode::<Attention>(&state),
        Err(snapshot::SnapshotError::TooLarge { .. })
    ));
}

mod display_replay {
    use matrix_session_rules::attention::{State, describe};
    use serde::Deserialize;
    use serde_json::{Value, json};

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        facts: [Value; 1],
    }

    fn answer(fact: &Value) -> Value {
        match fact["tag"].as_str().unwrap() {
            "counts" => {
                let mut requests = json!({});
                for row in fact["requests"].as_array().unwrap() {
                    requests[row["id"].as_str().unwrap()] = json!({
                        "question": row["question"],
                        "child": false,
                        "subagent_id": null,
                        "tool": null,
                    });
                }
                let state: State = serde_json::from_value(json!({
                    "requests": requests, "inputs": []
                }))
                .unwrap();
                json!({"tag": "counts", "summary": state.summary()})
            }
            "describe" => {
                let mut call = json!({"title": fact["title"]});
                if let Some(field) = fact.get("first") {
                    call["rawInput"][field["name"].as_str().unwrap()] = field["value"].clone();
                }
                let input = describe(&call, &fact["options"], fact["question"].as_bool().unwrap());
                json!({"tag": "describe", "input": input})
            }
            tag => panic!("unknown display case {tag}"),
        }
    }

    #[test]
    fn attention_display_matches_recorded_turns() {
        let replay: Value = serde_json::from_str(include_str!(
            "../../../actors/attention-display/tests/replay.json"
        ))
        .unwrap();
        let turns = replay["turns"].as_array().unwrap();
        assert!(!turns.is_empty());
        for turn in turns {
            let input = serde_json::from_value::<Input>(turn["input"].clone());
            let actual = match input {
                Ok(input) => json!({"state": null, "events": [answer(&input.facts[0])]}),
                Err(_) => json!("refuse"),
            };
            assert_eq!(
                actual.to_string(),
                turn["expect"].to_string(),
                "{}",
                turn["opId"]
            );
        }
    }
}
