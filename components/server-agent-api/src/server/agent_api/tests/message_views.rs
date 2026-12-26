//! No draft, attachment or queue storage is accessed.
use super::*;

fn project(input: &Value) -> Result<Value, String> {
    let args = &input["args"];
    match input["tag"].as_str().unwrap() {
        "queue" => {
            let messages: Vec<QueuedMessage> =
                serde_json::from_value(input["messages"].clone()).unwrap();
            message_page(&messages, args)
        }
        "message" => {
            let message: QueuedMessage = serde_json::from_value(input["message"].clone()).unwrap();
            let mut value = message_view(&message);
            text_window(&mut value, "text", args)?;
            Ok(value)
        }
        tag => {
            let mut document = input["document"].clone();
            let count = document["attachments"].as_u64().unwrap();
            document["attachments"] = json!(vec![Value::Null; count as usize]);
            let doc = serde_json::from_value(document).unwrap();
            let mut value = document_view(&doc, tag == "document");
            if tag == "document" {
                text_window(&mut value, "body", args)?;
            }
            Ok(value)
        }
    }
}

fn capture(cases: &mut Vec<Value>, input: Value) {
    cases.push(match project(&input) {
        Ok(v) => json!({"input":input,"bytes":v.to_string()}),
        Err(e) => json!({"input":input,"error":e}),
    });
}

fn fixtures() -> Vec<Value> {
    let mut cases = vec![];
    let first = json!({"id":"msg-a","text":"","content":[{"type":"text","text":"a🦀"},{"type":"image"},{"type":"text","text":"e\u{301}"}],"schedule":{"fire_at_ms":99}});
    let second = json!({"id":"msg-b","text":"explicit","content":[{"type":"text","text":"hidden"},{"type":"file","text":"label"}]});
    let third = json!({"id":"msg-c","text":"","content":[]});
    for args in [
        json!({}),
        json!({"limit":2,"chars":2}),
        json!({"after":"msg-a","limit":1}),
        json!({"after":"msg-c"}),
        json!({"after":"gone"}),
        json!({"after":null}),
        json!({"after":"","limit":101}),
        json!({"limit":0}),
        json!({"limit":100}),
        json!({"limit":-1}),
        json!({"chars":0}),
        json!({"limit":null,"chars":null}),
    ] {
        capture(
            &mut cases,
            json!({"tag":"queue","messages":[first,second,third],"args":args}),
        );
    }
    let many: Vec<_> = (0..21)
        .map(|i| json!({"id":format!("msg-{i}"),"text":"x","content":[]}))
        .collect();
    for args in [
        json!({}),
        json!({"limit":null}),
        json!({"after":"msg-0"}),
        json!({"limit":20}),
        json!({"limit":21}),
    ] {
        capture(
            &mut cases,
            json!({"tag":"queue","messages":many,"args":args}),
        );
    }
    for size in [400, 401] {
        let item = json!({"id":"long","text":"🦀".repeat(size),"content":[]});
        for args in [json!({}), json!({"chars":400})] {
            capture(
                &mut cases,
                json!({"tag":"queue","messages":[item],"args":args}),
            );
        }
    }
    for args in [
        json!({}),
        json!({"offset":1,"chars":2}),
        json!({"offset":90}),
        json!({"offset":-1}),
        json!({"chars":0}),
        json!({"offset":4294967296_u64}),
    ] {
        capture(
            &mut cases,
            json!({"tag":"message","message":first,"args":args}),
        );
    }
    let mut doc = json!({"id":"doc","kind":"document","title":"試","parent_id":null,"body":"a🦀b","attachments":2,
        "revision":8,"body_revision":7,"metadata_revision":6,"updated_at_ms":42,"deleted":false});
    for optional in [
        json!({}),
        json!({"source_session_id":"session"}),
        json!({"deleted":true,"trashed_at_ms":44}),
        json!({"deleted":true,"trashed_at_ms":44,"source_session_id":"session"}),
    ] {
        let mut row = doc.clone();
        row.as_object_mut()
            .unwrap()
            .extend(optional.as_object().unwrap().clone());
        for tag in ["document", "heading"] {
            capture(
                &mut cases,
                json!({"tag":tag,"document":row,"args":{"offset":1,"chars":1}}),
            );
        }
    }
    for (len, args) in [
        (1000, json!({})),
        (1001, json!({})),
        (1001, json!({"offset":null})),
        (1001, json!({"offset":0})),
        (4001, json!({"chars":4001})),
        (4001, json!({"offset":4000,"chars":1})),
    ] {
        doc["body"] = json!("a".repeat(len - 1) + "🦀");
        capture(
            &mut cases,
            json!({"tag":"document","document":doc,"args":args}),
        );
    }
    cases
}

#[test]
fn agent_read_oracle_messages() {
    let recorded: Vec<Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../actors/message-views/tests/oracle.json"
    )))
    .unwrap();
    let cases = fixtures();
    println!("{}", serde_json::to_string(&cases).unwrap());
    assert_eq!(cases.len(), recorded.len());
    for (index, (case, known)) in cases.iter().zip(&recorded).enumerate() {
        assert_eq!(case, known, "case {index}");
    }
}
