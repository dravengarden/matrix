//! Freeze response bytes before any JavaScript parsing or key reordering.
use super::super::json_reads;
use super::*;

fn capture(input: Value, result: Result<Value, String>) -> Value {
    match result {
        Ok(answer) => json!({"input":input,"bytes":answer.to_string()}),
        Err(error) => json!({"input":input,"error":error}),
    }
}

#[test]
fn agent_read_oracle_observation() {
    let mut cases = vec![];
    let data = json!({"array":[1,null,false,{"b":2,"a":3}],"text":"a🦀e\u{301}🦀","a/b":{"~x":null},"10":10,"2":2,"🐈":"cat","\u{e000}":"other"});
    for args in [
        json!({}),
        json!({"limit":2,"describe":false}),
        json!({"offset":2,"limit":1}),
        json!({"path":"a~1b/~0x"}),
        json!({"path":"array/01"}),
        json!({"path":"array/3/a"}),
        json!({"path":"array","offset":4}),
        json!({"path":"/array","offset":5,"chars":2}),
        json!({"path":"text","offset":1,"chars":3}),
        json!({"path":"text","offset":100}),
        json!({"path":"text","chars":0}),
        json!({"path":"text","describe":true,"offset":1}),
        json!({"path":"text","describe":true}),
        json!({"path":"missing/tail"}),
        json!({"path":"a~2"}),
        json!({"path":"🦀".repeat(128)}),
        json!({"path":null}),
        json!({"describe":null}),
        json!({"limit":0}),
        json!({"limit":201}),
        json!({"limit":200}),
        json!({"offset":-1}),
        json!({"path":"array","limit":2,"describe":true}),
        json!({"path":"array","offset":1,"limit":2}),
        json!({"path":"array/1","offset":1}),
        json!({"path":"array/2","describe":true}),
        json!({"path":"array/a\n\t\"\\🦀"}),
        json!({"path":"a~1b/missing"}),
    ] {
        cases.push(capture(
            json!({"tag":"select","data":data.to_string(),"args":args}),
            json_reads::select(&data, &args),
        ));
    }
    for (data, args) in [
        (Value::Null, json!({})),
        (json!("🦀"), json!({"describe":true})),
        (json!(["x".repeat(32764)]), json!({})),
        (json!(["x".repeat(32765)]), json!({})),
        (json!({"a":"\n".repeat(16384)}), json!({})),
        (json!({"a":[1,2]}), json!({"path":"missing","limit":0})),
        (json!(["abc", null]), json!({"limit":1})),
        (json!({"a":1}), json!({"offset":3})),
        (json!({"a":1}), json!({"offset":1})),
    ] {
        cases.push(capture(
            json!({"tag":"page","data":data.to_string(),"args":args}),
            json_reads::page(Some(&data), &args),
        ));
    }
    let (mut snapshot, mut bindings) = tests::fixture();
    snapshot.providers[0].activity = None;
    bindings.reverse();
    bindings.push(
        serde_json::from_value(json!({"account":"future-account","product":"Duplicate"})).unwrap(),
    );
    let refreshing = BTreeSet::from(["future-account".to_owned()]);
    let providers:Vec<_>=snapshot.providers.iter().map(|p|json!({
        "account":p.provider,"status":p.status,"source":p.source,"observed":p.observed_at_ms,
        "refresh":p.refresh,"error":p.error,"profile":p.account.as_ref().map(Value::to_string),
        "quota":p.rate_limits.as_ref().map(Value::to_string),"activity":p.activity.as_ref().map(Value::to_string)
    })).collect();
    let labels: Vec<_> = bindings
        .iter()
        .map(|b| json!({"account":b.account,"label":b.product_label()}))
        .collect();
    for (op, args) in [
        ("list", json!({})),
        ("list", json!({"limit":1})),
        ("list", json!({"limit":101})),
        ("list", json!({"limit":0})),
        ("list", json!({"after":"future-account"})),
        ("list", json!({"after":"not-collected"})),
        ("list", json!({"after":null})),
        ("read", json!({"account":"future-account"})),
        (
            "read",
            json!({"account":"future-account","section":"account"}),
        ),
        (
            "read",
            json!({"account":"future-account","section":"activity"}),
        ),
        (
            "read",
            json!({"account":"future-account","section":"other"}),
        ),
        (
            "read",
            json!({"account":"future-account","path":"rateLimits/primary","limit":1}),
        ),
        ("read", json!({"account":"future-account","path":"missing"})),
        ("read", json!({"account":"not-collected"})),
        ("read", json!({"account":"missing"})),
        ("read", json!({"account":null})),
    ] {
        let input = json!({"tag":op,"args":args,"bindings":labels,"observations":providers,"refreshing":refreshing,
            "nextRefresh":snapshot.next_refresh_at_ms,"interval":snapshot.refresh_interval_ms});
        cases.push(capture(
            input,
            project(
                &snapshot,
                &bindings,
                &refreshing,
                &format!("usage.{op}"),
                &args,
            ),
        ));
    }
    let recorded: Vec<Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../actors/observation-views/tests/oracle.json"
    )))
    .unwrap();
    for (index, (case, known)) in cases.iter().zip(&recorded).enumerate() {
        assert_eq!(case, known, "oracle case {index}");
    }
    assert_eq!(cases.len(), recorded.len());
}
