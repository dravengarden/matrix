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
