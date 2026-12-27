//! Session decisions exercised by the disposable guest example.
use serde_json::{Value, json};
fn decide(state: Value, step: Value) -> Value {
    let next = if step["operation"] == "stop" {
        "stop"
    } else {
        "second"
    };
    let input = json!({"state":state,"step":step,"next":next});
    let bytes = session_core::decide(&serde_json::to_vec(&input).unwrap()).unwrap();
    let result: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(result["code"], "accepted");
    result
}

pub fn enqueue(events: &[Value]) -> Value {
    let started = events.last().unwrap();
    assert_eq!(started["event"], "turn_started");
    assert_eq!(started["turn_id"], "first");
    let state = json!({"phase":"running","queue":[],"stopped":false,"epoch":1,
        "through":events.len(),"missing_until":0,"attempt_id":"first","current":"one","starts":1});
    let result = decide(
        state,
        json!({"operation":"submit","attempt_id":"second","item":"two"}),
    );
    assert!(result.get("action").is_none());
    assert_eq!(result["state"]["queue"], json!(["two"]));
    result["state"].clone()
}

pub fn stop(state: Value) -> Value {
    let result = decide(state, json!({"operation":"stop","attempt_id":"first"}));
    assert_eq!(result["action"], "stop");
    result["state"].clone()
}

pub fn release(mut state: Value, events: &[Value]) -> Option<String> {
    let through = state["through"].as_u64().unwrap();
    for (i, event) in events.iter().enumerate() {
        if (i as u64) < through {
            continue;
        }
        let operation = match event["event"].as_str().unwrap() {
            "turn_ended" if event["turn_id"] == "first" => "finished",
            "permission_request" => "question",
            "update" | "permission_resolved" => "echo",
            _ => panic!("unexpected first turn event"),
        };
        let result = decide(
            state,
            json!({"operation":operation,"attempt_id":"first",
            "source":{"session":"n-test","epoch":1,"sequence":i+1,"attempt_id":"first"}}),
        );
        if result["action"] == "write_prompt" {
            assert_eq!(operation, "finished");
            return Some(result["state"]["current"].as_str().unwrap().into());
        }
        state = result["state"].clone();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_does_not_end_a_turn() {
        let mut events = vec![
            json!({"event":"ready"}),
            json!({"event":"turn_started","turn_id":"first"}),
        ];
        let state = enqueue(&events);
        for name in ["update", "permission_request", "permission_resolved"] {
            events.push(json!({"event":name}));
            assert_eq!(release(state.clone(), &events), None);
        }
        events.push(json!({"event":"turn_ended","turn_id":"first"}));
        assert_eq!(release(stop(state.clone()), &events), None);
        assert_eq!(release(state, &events).as_deref(), Some("two"));
    }
}
