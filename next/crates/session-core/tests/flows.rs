use serde_json::{Value, json};

fn ready() -> Value {
    json!({"phase":"ready","queue":[],"stopped":false,"epoch":1,
        "through":0,"missing_until":0,"starts":1})
}

fn apply(s: &mut Value, step: Value, next: &str) -> Value {
    let call = json!({"state":s,"step":step,"next":next,
        "admission":{"held":false,"spaced":true,"brake":false}});
    let bytes = session_core::decide(&serde_json::to_vec(&call).unwrap())
        .unwrap_or_else(|| panic!("refused {step}"));
    let reply: Value = serde_json::from_slice(&bytes).unwrap();
    *s = reply["state"].clone();
    reply
}

fn command(s: &mut Value, op: &str, id: &str) -> Value {
    apply(s, json!({"operation":op,"attempt_id":id}), id)
}

fn result(s: &mut Value, op: &str, id: &str) -> Value {
    apply(s, json!({"operation":op,"attempt_id":id}), "next")
}

fn event(s: &mut Value, op: &str, seq: u64, id: Option<&str>) -> Value {
    let mut source = json!({"session":"x","epoch":s["epoch"],"sequence":seq});
    if let Some(id) = id {
        source["attempt_id"] = json!(id);
    }
    apply(
        s,
        json!({"operation":op,"attempt_id":id.unwrap_or("event"),"source":source}),
        &format!("dispatch-{seq}"),
    )
}

fn submit(s: &mut Value, id: &str) -> Value {
    apply(
        s,
        json!({"operation":"submit","item":id,"attempt_id":id}),
        id,
    )
}

#[test]
fn idle_and_starting_exits_do_not_require_an_attempt() {
    let mut s = ready();
    submit(&mut s, "a");
    event(&mut s, "finished", 1, Some("a"));
    assert_eq!(s["phase"], "ready");
    event(&mut s, "exit", 2, None);
    assert_eq!(s["phase"], "cold");
    assert!(submit(&mut s, "b").get("action").is_none());
    command(&mut s, "resume", "resume");
    assert_eq!(command(&mut s, "start", "new")["action"], "start_worker");
    event(&mut s, "exit", 3, None);
    assert_eq!(s["phase"], "cold");
    assert_eq!(result(&mut s, "written", "new")["code"], "stale");
    assert_eq!(s["queue"], json!(["b"]));
}

#[test]
fn a_person_can_stop_again_after_non_write_or_gap_without_resuming() {
    let mut s = ready();
    submit(&mut s, "a");
    submit(&mut s, "b");
    assert_eq!(command(&mut s, "stop", "first")["action"], "stop");
    result(&mut s, "not_written", "first");
    assert_eq!(command(&mut s, "stop", "second")["action"], "stop");
    assert_eq!(s["stop_id"], "second");
    result(&mut s, "timeout", "second");
    assert_eq!(command(&mut s, "stop", "third")["code"], "duplicate");
    assert_eq!(s["stop_id"], "second");
}

#[test]
fn a_person_can_stop_after_a_gap_without_resuming() {
    let mut s = ready();
    submit(&mut s, "a");
    submit(&mut s, "b");
    assert_eq!(event(&mut s, "question", 2, Some("a"))["code"], "gap");
    assert!(command(&mut s, "stop", "held").get("action").is_none());
    event(&mut s, "echo", 1, Some("a"));
    assert!(
        event(&mut s, "question", 2, Some("a"))
            .get("action")
            .is_none()
    );
    assert_eq!(command(&mut s, "stop", "fresh")["action"], "stop");
    assert!(
        event(&mut s, "finished", 3, Some("a"))
            .get("action")
            .is_none()
    );
    assert_eq!(s["queue"], json!(["b"]));
    assert_eq!(s["stopped"], true);
}

#[test]
fn session_sequence_survives_worker_replacement_across_two_turns() {
    let mut s = ready();
    submit(&mut s, "a");
    submit(&mut s, "b");
    // Synthetic transcript projection. Raw positions 1..10 include
    // machine-only frames. Only the accepted records have session numbers.
    let mut dense = 0;
    for kind in [
        "ready",
        "status",
        "conversation_id",
        "echo",
        "update",
        "finished",
        "status",
        "echo",
        "question",
        "exit",
    ] {
        if matches!(kind, "echo" | "finished" | "question" | "exit") {
            dense += 1;
            let attempt = if dense <= 2 { "a" } else { "dispatch-2" };
            let reply = event(&mut s, kind, dense, Some(attempt));
            assert_eq!(reply["code"], "accepted");
            if kind == "finished" {
                assert_eq!(reply["action"], "write_prompt");
                assert_eq!(s["current"], "b");
            }
        }
    }
    assert_eq!(s["phase"], "cold");
    assert_eq!(s["through"], 5);
    submit(&mut s, "c");
    command(&mut s, "resume", "resume");
    command(&mut s, "start", "new");
    assert_eq!(s["through"], 5);
    assert_eq!(result(&mut s, "written", "new")["action"], "write_prompt");
    // Even though the replacement restarts its raw positions, the next
    // accepted event is number six.
    assert_eq!(event(&mut s, "echo", 6, Some("next"))["code"], "accepted");
    assert_eq!(s["through"], 6);
    assert_eq!(s["missing_until"], 0);
}
