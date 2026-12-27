use actor_contract::{ActorInput, Commit, Manifest, Proposal, Turn};
use serde_json::{Value, json};

fn roundtrip<T: serde::de::DeserializeOwned + serde::Serialize>(v: &Value) -> Option<Value> {
    let parsed: T = actor_contract::decode(&serde_json::to_vec(v).unwrap()).ok()?;
    Some(serde_json::to_value(parsed).unwrap())
}

#[test]
fn shared_cases() {
    let cases: Vec<(String, bool, Value)> =
        serde_json::from_str(include_str!("cases.json")).unwrap();
    for (name, ok, value) in cases {
        let result = match name.as_str() {
            "Attempt" => roundtrip::<actor_contract::Attempt>(&value),
            "ActorInput" => roundtrip::<ActorInput>(&value),
            "Commit" => roundtrip::<Commit>(&value),
            "Manifest" => roundtrip::<Manifest>(&value),
            "Turn" => roundtrip::<Turn>(&value),
            _ => panic!("unknown fixture {name}"),
        };
        assert_eq!(result.as_ref(), ok.then_some(&value), "{name}: {value}");
    }
}

#[test]
fn limit_and_field_error() {
    let mut proposal =
        json!({"state":"","log":vec![""; 128],"messages":[],"timers":[],"effects":[]});
    assert!(roundtrip::<Proposal>(&proposal).is_some());
    proposal["log"].as_array_mut().unwrap().push(json!("over"));
    let err = serde_json::from_value::<Proposal>(proposal)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("log") && err.contains("128") && err.contains("129"),
        "{err}"
    );
}

#[test]
fn invalid_identifier() {
    let bad = json!({"now_ms":1,"input_id":"!","state":"","input":{"tag":"message","payload":""}});
    assert!(roundtrip::<ActorInput>(&bad).is_none());
}

#[test]
fn byte_budget_and_duplicate_keys() {
    let mut bytes = br#""stale""#.to_vec();
    bytes.resize(1048576, b' ');
    assert_eq!(
        actor_contract::decode::<Commit>(&bytes).unwrap(),
        Commit::Stale
    );
    bytes.push(b' ');
    assert!(actor_contract::decode::<Commit>(&bytes).is_err());
    let dup = br#"{"now_ms":1,"input_id":"x","input_id":"y","state":"","input":{"tag":"message","payload":""}}"#;
    assert!(actor_contract::decode::<ActorInput>(dup).is_err());
}

const STATE: usize = 106_496;
const PAYLOAD: usize = 65_536;

#[test]
fn bounded_state_and_payload_fit_together_after_escaping() {
    let state = "\0".repeat(STATE);
    let payload = "\0".repeat(PAYLOAD);
    let id = "z".repeat(256);
    let max = 9_007_199_254_740_991_u64;
    for input in [
        json!({"tag":"timer","timer_id":id,"payload":payload}),
        json!({"tag":"message","payload":payload}),
        json!({"tag":"worker_event","payload":payload}),
        json!({"tag":"message","payload":json!({"tag":"stop","prompt":id}).to_string()}),
    ] {
        let bytes =
            serde_json::to_vec(&json!({"now_ms":max,"input_id":id,"state":state,"input":input}))
                .unwrap();
        assert!(bytes.len() <= 1 << 20);
        actor_contract::decode::<ActorInput>(&bytes).unwrap();
    }
    let mut input = json!({"now_ms":0,"input_id":"x","state":"","input":{"tag":"message","payload":"🦀".repeat(PAYLOAD)}});
    assert!(roundtrip::<ActorInput>(&input).is_some());
    input["input"]["payload"] = json!("x".repeat(PAYLOAD + 1));
    assert!(roundtrip::<ActorInput>(&input).is_none());
}

#[test]
fn proposal_cannot_block_the_next_turn() {
    let mut p = json!({"state":"x".repeat(STATE),"log":[],"messages":[],"timers":[],"effects":[]});
    assert!(roundtrip::<Proposal>(&p).is_some());
    for len in [STATE + 1, 1_048_400] {
        p["state"] = json!("x".repeat(len));
        assert!(roundtrip::<Proposal>(&p).is_none());
    }
    p["state"] = json!("");
    for (field, row) in [
        (
            "messages",
            json!({"actor":"a","input_id":"m","input":{"tag":"message","payload":"x".repeat(PAYLOAD+1)}}),
        ),
        (
            "timers",
            json!({"due_ms":0,"timer":{"tag":"timer","timer_id":"t","payload":"x".repeat(PAYLOAD+1)}}),
        ),
        (
            "effects",
            json!({"kind":"test","effect_id":"e","class":"lookup","payload":"x".repeat(PAYLOAD+1)}),
        ),
    ] {
        p[field] = json!([row]);
        assert!(roundtrip::<Proposal>(&p).is_none(), "{field}");
        p[field] = json!([]);
    }
}

#[test]
fn command_boundaries() {
    let cases: std::collections::BTreeMap<String, Vec<(bool, Value)>> =
        serde_json::from_str(include_str!("commands.json")).unwrap();
    for (name, fixtures) in cases {
        for (valid, value) in fixtures {
            let result = match name.as_str() {
                "PromptRef" => roundtrip::<actor_contract::PromptRef>(&value),
                "ReplyRef" => roundtrip::<actor_contract::ReplyRef>(&value),
                "CommandAnswer" => roundtrip::<actor_contract::CommandAnswer>(&value),
                "Proposal" => roundtrip::<Proposal>(&value),
                "Resume" => roundtrip::<actor_contract::Resume>(&value),
                "PromptState" => roundtrip::<actor_contract::PromptState>(&value),
                "StartState" => roundtrip::<actor_contract::StartState>(&value),
                _ => panic!("unknown fixture {name}"),
            };
            assert_eq!(result.as_ref(), valid.then_some(&value), "{name}: {value}");
        }
    }
}
