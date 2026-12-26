use super::*;

fn hover_value(path: &str, blocks: &Value) -> Value {
    let contents: Vec<CodeHoverBlock> = serde_json::from_value(blocks.clone()).unwrap();
    let (contents, truncated) = bounded_contents(contents);
    json!({"path":path,"state":"complete","precision":"language_server","bufferSnapshot":language()["bufferSnapshot"],"contents":contents,"truncated":truncated})
}

fn fixtures() -> Vec<Value> {
    let mut cases = vec![];
    let counts = json!({"error":3,"warning":1,"information":2,"hint":0});
    let current = json!({"path":"資料.rs","state":"document_current","counts":counts});
    let stale = json!({"path":"old.rs","state":"stale","sourceState":"changed","counts":counts});
    let missing = json!({"path":"other.rs","state":"not_open"});
    for files in [
        json!([]),
        json!([missing]),
        json!([current]),
        json!([current, stale]),
        json!([stale, missing]),
        json!([current,{"path":"b","state":"last_observed","counts":counts}]),
        json!([{"path":"empty","state":"document_current","counts":{"error":0,"warning":0,"information":0,"hint":0}}]),
    ] {
        let input = json!({"tag":"summary","files":files});
        let value = super::super::super::summary::project(input.clone());
        cases.push(json!({"input":input,"bytes":value.to_string()}));
    }
    let block = |n: usize| json!({"text":"🦀".repeat(n),"language":null,"markdown":true});
    let mut add = |path: &str, blocks: Value| {
        let result = bounded_reply(hover_value(path, &blocks));
        let input = json!({"tag":"hover","path":path,"bufferSnapshot":language()["bufferSnapshot"],"contents":blocks});
        cases.push(json!({"input":input,"bytes":result.to_string()}));
    };
    add("a.rs", json!([]));
    for len in [1999, 2000, 2001] {
        add("a.rs", json!([block(len)]));
        add("a.rs", json!([block(len), block(2)]));
    }
    for len in [63, 64, 65] {
        add(
            "a.rs",
            json!([{"text":"e\u{301}","language":"🦀".repeat(len),"markdown":false}]),
        );
    }
    for len in [8, 9] {
        add("a.rs", json!(vec![block(2); len]));
    }
    let blocks = json!([{"text":"\0".repeat(1900),"language":null,"markdown":false}]);
    let overhead = serde_json::to_vec(&hover_value("", &blocks)).unwrap().len();
    for length in [12287, 12288, 12289] {
        add(&"a".repeat(length - overhead), blocks.clone());
    }
    cases
}

#[test]
fn agent_read_oracle_code() {
    let cases = fixtures();
    println!("{}", serde_json::to_string(&cases).unwrap());
    let stored: Vec<Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../actors/code-observations/tests/oracle.json"
    )))
    .unwrap();
    assert_eq!(cases, stored);
}
