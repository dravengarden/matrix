//! The live Rust reader is the oracle for the disconnected view. Only the
//! signed cursor and the wire representation of the page differ.
use super::super::super::{EventQuery, errors};
use super::*;
use crate::core::{Envelope, Event, Status};

fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn event(v: &Value) -> Envelope {
    let event = match text(&v["kind"]) {
        "agent" | "user" => Event::Update {
            update: json!({
                "sessionUpdate":format!("{}_message_chunk",text(&v["kind"])),
                "content":{"type":"text","text":v["text"]}
            }),
        },
        "tool_call" => Event::Update {
            update: json!({"sessionUpdate":"tool_call",
            "toolCallId":v["tool"]["id"],"title":v["tool"]["title"]}),
        },
        "lifecycle" => Event::Lifecycle {
            status: Status::Running,
            detail: Some(text(&v["detail"]).into()),
        },
        other => panic!("unknown event {other}"),
    };
    Envelope {
        seq: v["seq"].as_u64().unwrap(),
        event,
        session_id: "s".into(),
        cmid: None,
    }
}

fn transcript(input: &Value, repeat: u64) -> Value {
    let q = match EventQuery::parse(input) {
        Ok(q) => q,
        Err(e) => return json!({"error":e}),
    };
    let window: Vec<_> = if repeat == 0 {
        input["window"]
            .as_array()
            .unwrap()
            .iter()
            .map(event)
            .collect()
    } else {
        (1..=repeat)
            .map(|seq| event(&json!({"seq":seq,"kind":"agent","text":"x"})))
            .collect()
    };
    json!({"transcript": q.page(&window,input["reachedStart"].as_bool().unwrap())})
}

fn find(input: &Value, repeat: u64) -> Value {
    let mut p = plan::parse(input["query"].clone()).unwrap();
    let mut s = Snapshot::default();
    if repeat == 0 {
        for row in input["rows"].as_array().unwrap() {
            s.insert(row.clone())
        }
    } else {
        for i in 0..repeat {
            s.insert(json!({"ref":format!("session:{i:04}"),"kind":"session","rev":"1","name":"n","state":"ok","summary":""}));
        }
    }
    assert!(s.cards.len() <= 4096);
    // Mint a real continuation, including the deliberately past-end one.
    // Never put a process-local signature into the fixture.
    let offset = input["offset"].as_u64().unwrap();
    let binding = digest(&json!([
        "fixture",
        p.hash,
        [[s.cards, s.meta, s.tombstones, s.source_rev]]
    ]));
    if offset > 0 {
        p.q["cursor"] = json!(cursor(&binding, offset, 0));
    }
    let out = match execute("fixture", &p, &[s]) {
        Ok(out) => out,
        Err(e) => return json!({"error":e}),
    };
    let states = out["refine"]["state"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| json!({"name":pair[0],"count":pair[1]}))
        .collect::<Vec<_>>();
    let mut page =
        json!({"total":out["total"],"take":out["take"],"rows":out["items"],"states":states});
    if let Some(token) = out.get("next") {
        p.q["cursor"] = token.clone();
        page["next"] = json!(resume(&p, &binding).unwrap().unwrap().0);
    }
    json!({"page":page})
}

fn expected(input: &Value, repeat: u64) -> Value {
    match text(&input["tag"]) {
        "plan" if input["query"].get("describe").is_some() => {
            let p = plan::parse(input["query"].clone()).unwrap();
            json!({"text":schema::describe(&p,Profile::ALL).unwrap()})
        }
        "plan" => find(input, repeat),
        "events" => transcript(input, repeat),
        "problem" => {
            let error = format!("{}: {}", text(&input["code"]), text(&input["detail"]));
            json!({"problem":errors::call_error(text(&input["op"]),text(&input["echo"]),error)})
        }
        tag => panic!("unknown operation {tag}"),
    }
}

#[test]
fn agent_api_view_edges() {
    let recorded: Vec<Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../actors/agent-api-views/tests/edges.json"
    )))
    .unwrap();
    assert_eq!(recorded.len(), 30);
    for case in recorded {
        let answer = expected(&case["input"], case["repeat"].as_u64().unwrap());
        // With --nocapture the same test also exports the Rust answers.
        if std::env::args().any(|arg| arg == "--nocapture" || arg == "--no-capture") {
            println!("VIEW_EDGE {}", json!([case["name"], answer]));
        }
        assert_eq!(answer, case["expected"], "{}", case["name"]);
    }
}
