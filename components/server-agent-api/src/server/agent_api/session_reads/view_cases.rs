//! Capture the actual Agent API outputs on an isolated, memory-only Hub.
use super::*;
use crate::core::{Hub, SessionOrigin, SessionRegistration};

fn leaves(value: &Value, parts: &mut Vec<String>, out: &mut Vec<Value>) {
    match value {
        Value::String(s) => out.push(json!({"parts":parts,"text":s})),
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                parts.push(i.to_string());
                leaves(item, parts, out);
                parts.pop();
            }
        }
        Value::Object(items) => {
            for (key, item) in items {
                parts.push(key.clone());
                leaves(item, parts, out);
                parts.pop();
            }
        }
        _ => {}
    }
}

fn case(input: Value, answer: Result<Value, String>) -> Value {
    match answer {
        Ok(v) => json!({"input":input,"bytes":v.to_string()}),
        Err(e) => json!({"input":input,"error":e}),
    }
}

#[tokio::test]
async fn agent_read_oracle_search() {
    let hub = Hub::new();
    let mut cases = vec![];
    for (id, title, workspace) in [
        ("s-3", "CHECK 🦀", Some("blue")),
        ("s-2", "检查 İSTANBUL", Some("green")),
        ("s-1", "ΟΣ", None),
    ] {
        hub.create_session(SessionRegistration {
            id: id.into(),
            provider: "fixture".into(),
            provider_account_id: Default::default(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "machine".into(),
            workspace_id: workspace.map(|w| format!("ws-{w}")),
            workspace_name: workspace.map(str::to_owned),
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/sample".into(),
            title: title.into(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some("owner".into()),
            owner_username: None,
        });
    }
    let rows=["s-3","s-2","s-1"].map(|id|{
        let info=hub.session_info(id).unwrap();
        json!({"workspaceId":info.meta.workspace_id,"workspaceName":info.meta.workspace_name,"view":session_view(&info)})
    });
    for args in [
        json!({}),
        json!({"limit":1}),
        json!({"after":"s-1","limit":2}),
        json!({"after":"s-3"}),
        json!({"query":"检查","workspace":"ws-green","provider":"fixture","machine":"machine"}),
        json!({"query":"i\u{307}s","workspace":"green"}),
        json!({"query":"ος"}),
        json!({"query":"check","machine":"different"}),
        json!({"status":"absent"}),
        json!({"query":null}),
        json!({"query":"  "}),
        json!({"provider":""}),
        json!({"after":null}),
        json!({"limit":0}),
        json!({"limit":200}),
        json!({"limit":201}),
        json!({"status":"🦀".repeat(9)}),
        json!({"query":"🦀".repeat(64)}),
        json!({"query":"🦀".repeat(65)}),
    ] {
        cases.push(case(
            json!({"tag":"list","args":args,"rows":rows}),
            list(&hub, Some("owner"), &args),
        ));
    }
    let parent = hub.session_info("s-1").unwrap().meta;
    for text in [
        "only oldest NEEDLE",
        "🦀🦀İΣa Needle",
        "🦀prefix Kelvin café",
        "a needle and a needle",
    ] {
        hub.push(
            &parent.id,
            Event::Update {
                update: json!({"a~/b":[null,0,{"str":text}],"z":false}),
            },
        );
    }
    for args in [
        json!({"query":"needle","limit":1}),
        json!({"query":"needle","before":3,"chars":6}),
        json!({"query":"oldest","limit":1}),
        json!({"query":"needle","before":0}),
        json!({"query":"needle","before":null,"limit":null,"chars":null}),
        json!({"query":"Needle","chars":7}),
        json!({"query":"NEEDLE","chars":1001}),
        json!({"query":"\u{307}σ","chars":2}),
        json!({"query":"kelvin"}),
        json!({"query":"CAFÉ"}),
        json!({"query":"café","chars":4}),
        json!({"query":"Σa"}),
        json!({"query":"🦀","limit":64}),
        json!({"query":"needle","chars":5}),
        json!({"query":"x","chars":0}),
        json!({"query":null}),
        json!({"query":""}),
        json!({"query":"a\0b"}),
        json!({"query":"🦀".repeat(65)}),
        json!({"query":"x","limit":0}),
        json!({"query":"x","limit":65}),
        json!({"query":"x","before":-1}),
    ] {
        let before = args["before"].as_u64().unwrap_or(i64::MAX as u64);
        let (events, start) = hub
            .log_window(&parent.id, None, Some(before), 256, |_| true)
            .unwrap();
        let events:Vec<_>=events.iter().rev().map(|e|{
            let value=serde_json::to_value(&e.event).unwrap();
            let mut strings=vec![];
            leaves(&value,&mut vec![],&mut strings);
            json!({"seq":e.seq,"revision":crate::managed_calls::canonical_digest(&value),"strings":strings})
        }).collect();
        let input =
            json!({"tag":"search","args":args,"events":events,"start":start,"source":"memory"});
        cases.push(case(
            input,
            super::super::event_reads::search(&hub, None, &parent, false, &args).await,
        ));
    }
    println!("{}", serde_json::to_string(&cases).unwrap());
    let recorded: Vec<Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../actors/session-search/tests/oracle.json"
    )))
    .unwrap();
    for (index, (case, known)) in cases.iter().zip(&recorded).enumerate() {
        assert_eq!(case, known, "oracle case {index}");
    }
    assert_eq!(cases.len(), recorded.len());
}
