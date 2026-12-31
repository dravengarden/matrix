//! The contract of the old session.* reads.
//!
//! `old.json` was recorded on 2026-12-31 from the old Matrix on its live
//! service (API revision 19d1399835ea4e15), through a read program of one of
//! its sessions: every refusal in full, and of the answers only the field
//! names, the types and the default sizes. The answers with content are the
//! recorded sessions.* ones, which the old service took from the same reader.
use super::*;
use crate::host::mcp::{
    Door,
    sessions::tests::{fixture_of, frame_of, invoke},
};
use anyhow::Result;
use serde_json::Value;

const ME: &str = "n-parent";

fn old() -> Value {
    serde_json::from_str(include_str!("old.json")).unwrap()
}

/// The echo is compared by value: the two services order its keys differently.
fn split(message: &str) -> (String, Value) {
    let (head, rest) = message.split_once("; received ").expect("echo");
    let end = rest.rfind("; see ").expect("help");
    let echo = serde_json::from_str(&rest[..end]).expect("whole echo");
    (format!("{head}{}", &rest[end..]), echo)
}

#[tokio::test]
async fn refusals_are_the_old_ones() -> Result<()> {
    let (_dir, door) = fixture_of(ME)?;
    let old = old();
    for row in old["refusals"].as_array().unwrap() {
        let (op, args, expected) = (row[0].as_str().unwrap(), &row[1], &row[2]);
        let actual = invoke(&door, op, args.clone()).await;
        assert_eq!(actual["error"]["code"], expected["code"], "{op} {args}");
        assert_eq!(
            split(actual["error"]["message"].as_str().unwrap()),
            split(expected["message"].as_str().unwrap()),
            "{op} {args}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn answers_are_those_of_the_same_reader() -> Result<()> {
    let (_dir, door) = fixture_of(ME)?;
    let requests: Vec<(String, Value)> =
        serde_json::from_str(include_str!("../sessions/requests.json"))?;
    let answers: Vec<Value> = serde_json::from_str(include_str!("../sessions/main.json"))?;
    let mut compared = 0;
    for ((op, mut args), mut expected) in requests.into_iter().zip(answers) {
        // These two also show the launch, which the recorded session lacks.
        if matches!(
            op.as_str(),
            "sessions.list" | "sessions.info" | "sessions.usage"
        ) || expected.get("Ok").is_none()
        {
            continue;
        }
        args.as_object_mut().unwrap().remove("session_id");
        if expected["Ok"]["source"] == "memory" {
            expected["Ok"]["source"] = json!("durable");
        }
        let op = op.replace("sessions.", "session.");
        let actual = invoke(&door, &op, args.clone()).await;
        assert_eq!(actual["value"], expected["Ok"], "{op} {args} {actual}");
        compared += 1;
    }
    assert_eq!(compared, 10);
    Ok(())
}

fn same_shape(actual: &Value, old: &Value, at: &str) {
    match old {
        // Any content.
        Value::Object(fields) if fields.is_empty() => assert!(actual.is_object(), "{at}"),
        // Fields that may be null, as in the old types.
        Value::Object(_) if actual.is_null() => {
            assert!(
                ["/execution", "/next"].iter().any(|end| at.ends_with(end)),
                "{at} is null"
            );
        }
        Value::Object(fields) => {
            let actual = actual.as_object().unwrap_or_else(|| panic!("{at}"));
            let names = |map: &serde_json::Map<String, Value>| {
                let mut names: Vec<_> = map.keys().cloned().collect();
                names.sort();
                names
            };
            assert_eq!(names(actual), names(fields), "{at}");
            for (name, old) in fields {
                same_shape(&actual[name], old, &format!("{at}/{name}"));
            }
        }
        Value::Array(items) => {
            let actual = actual.as_array().unwrap_or_else(|| panic!("{at}"));
            if let Some(old) = items.first() {
                same_shape(&actual[0], old, &format!("{at}/0"));
            }
        }
        _ => {
            let kind = match actual {
                Value::Null => "null",
                Value::Bool(_) => "boolean",
                Value::Number(_) => "number",
                Value::String(_) => "string",
                _ => "other",
            };
            assert_eq!(kind, old, "{at}");
        }
    }
}

fn longest(items: &Value) -> usize {
    let items = items.as_array().unwrap().iter();
    items
        .filter_map(|item| item["text"].as_str())
        .map(|text| text.chars().count())
        .max()
        .unwrap()
}

#[tokio::test]
async fn names_types_and_default_sizes_are_the_old_ones() -> Result<()> {
    let (_dir, door) = fixture_of(ME)?;
    door.root.journal().write_with(|tx| {
        let long = "the text ".repeat(80);
        for seq in 2..82 {
            let kind = ["user_message_chunk", "agent_message_chunk"][seq as usize % 2];
            let update =
                json!({"sessionUpdate":kind,"content":{"type":"text","text":long}});
            frame_of(tx, ME, seq, json!({"event":"update","update":update}))?;
        }
        let call = json!({"sessionUpdate":"tool_call","toolCallId":"t","title":"Read","kind":"read","status":"completed"});
        frame_of(tx, ME, 82, json!({"event":"update","update":call}))?;
        frame_of(tx, ME, 83, json!({"event":"context_usage","used":34,"size":100,"raw":{},"observed_at_ms":7}))?;
        tx.execute("UPDATE service_frames SET kind='context_usage' WHERE position=83", [])?;
        Ok(())
    })?;
    let old = old();
    let (shapes, sizes) = (&old["shapes"], &old["sizes"]);
    let read = async |op: &str, args: Value| {
        let mut answer = invoke(&door, &format!("session.{op}"), args).await;
        assert_eq!(answer["state"], "ok", "{op} {answer}");
        answer["value"].take()
    };
    for (op, args) in [
        ("info", json!({})),
        ("usage", json!({})),
        ("queue", json!({})),
        ("drafts", json!({"chars":5})),
        ("message", json!({"id":"q2","chars":5})),
        ("event", json!({"seq":0})),
    ] {
        same_shape(&read(op, args).await, &shapes[op], op);
    }
    let text = json!({"seq":0,"path":"/update/content/text"});
    same_shape(
        &read("event", text).await,
        &shapes["event_text"],
        "event_text",
    );
    for op in ["events", "history"] {
        let page = read(op, json!({})).await;
        same_shape(&page, &shapes[op], op);
        let items = page["items"].as_array().unwrap();
        assert_eq!(items.len(), sizes[op], "{op}");
        assert_eq!(longest(&page["items"]), sizes["events_text"], "{op}");
        same_shape(&items[19], &shapes["tool"], "tool");
    }
    let one = read("events", json!({"before":1})).await;
    same_shape(&one["items"][0], &shapes["agent"], "agent");
    let found = read("search", json!({"query":"the"})).await;
    same_shape(&found, &shapes["search"], "search");
    same_shape(&found["matches"][0], &shapes["match"], "match");
    assert_eq!(found["matches"].as_array().unwrap().len(), sizes["search"]);
    assert_eq!(longest(&found["matches"]), sizes["search_text"]);
    Ok(())
}

async fn code(door: &Door, op: &str, args: Value) -> Value {
    invoke(door, op, args).await["error"]["code"].take()
}

#[tokio::test]
async fn only_the_binding_names_the_session() -> Result<()> {
    let (_dir, mut door) = fixture_of(ME)?;
    // Naming another session is refused, never followed, also by its owner.
    for op in FAMILY.operations {
        for other in ["foreign", "mine", ME] {
            let mut args = json!({"session_id":other});
            if *op == "session.search" {
                args["query"] = json!("reply");
            }
            assert_eq!(code(&door, op, args).await, "invalid_argument", "{op}");
        }
    }
    for op in ["session.info", "session.usage"] {
        assert_eq!(
            code(&door, op, json!({"id":"foreign"})).await,
            "invalid_argument"
        );
    }
    let info = async |door: &Door| invoke(door, "session.info", json!({})).await;
    assert_eq!(info(&door).await["value"]["id"], ME);
    // A mute and a pending review do not blind the agent.
    let db = door.root.journal().clone();
    db.write_with(|tx| {
        tx.execute("INSERT INTO service_muted VALUES('n-parent')", [])?;
        tx.execute("INSERT INTO service_unbound VALUES(1,'n-parent','w',1)", [])?;
        Ok(())
    })?;
    assert_eq!(info(&door).await["value"]["id"], ME);
    // An older launch, the trash and the mode list do.
    door.binding.epoch += 1;
    assert_eq!(info(&door).await["error"]["code"], "not_found");
    door.binding.epoch -= 1;
    db.write_with(|tx| {
        tx.execute("INSERT INTO service_trash VALUES('n-parent',1)", [])?;
        Ok(())
    })?;
    assert_eq!(info(&door).await["error"]["code"], "not_found");
    door.policy.mode = Mode::List;
    assert_eq!(info(&door).await["state"], "error");
    Ok(())
}
