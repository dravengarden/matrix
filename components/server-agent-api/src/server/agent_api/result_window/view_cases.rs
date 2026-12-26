//! The stored result and expected bytes both come from serde_json in this graph.
use super::*;

#[test]
fn agent_read_oracle_result() {
    let mut cases = vec![];
    for (mut result, args) in [
        (
            json!({"text":"a🦀b\u{301}c","diagnostics":null,"raw_events":[1],"meta":2,"headers":[]}),
            json!({"offset":1,"chars":3}),
        ),
        (
            json!({"text":"a🦀bc","meta":{"x":true}}),
            json!({"compact":false,"chars":2}),
        ),
        (json!({"text":null,"meta":1}), json!({})),
        (json!({"text":""}), json!({"offset":0})),
        (json!({"text":"abc"}), json!({"offset":100})),
        (
            json!({"text":"abc"}),
            json!({"compact":null,"offset":null,"chars":null}),
        ),
        (json!({"text":"x".repeat(1000)}), json!({})),
        (json!({"text":"x".repeat(1001)}), json!({})),
        (json!({"text":"x".repeat(1001)}), json!({"offset":1})),
        (json!({"text":"x".repeat(12001)}), json!({"chars":12001})),
        (json!({"text":"x".repeat(12000)}), json!({"chars":12000})),
        (json!({"text":"🦀".repeat(5000)}), json!({"chars":12000})),
        (
            json!({"text":"中\n\"\\".repeat(2000)}),
            json!({"chars":12000}),
        ),
        (
            json!({"text":"abc","structured":{"items":[1],"verdict":"yes","extra":{"a":null},"score":0,"b":true,"n":null}}),
            json!({"chars":2}),
        ),
        (
            json!({"structured":{"items":[1],"value":null},"range":{"offset":2,"next":null,"total":2}}),
            json!({}),
        ),
        (
            json!({"text":"abc","structured":{"rows":["a".repeat(15000)],"verdict":"done"}}),
            json!({"chars":3}),
        ),
        (
            json!({"text":"abc","structured":{"rows":[1],"verdict":"done"}}),
            json!({}),
        ),
        (
            json!({"text":"abc","meta":"m".repeat(15000)}),
            json!({"compact":false}),
        ),
        (json!({"text":"x"}), json!({"offset":4294967296_u64})),
        (json!({"text":"x"}), json!({"offset":-1})),
        (json!({"text":"x"}), json!({"chars":0})),
        (json!({"text":"x"}), json!({"compact":"no"})),
        (
            json!({"text":"x"}),
            json!({"offset":-1,"chars":0,"compact":"no"}),
        ),
    ] {
        let input = json!({"result":result.to_string(),"args":args});
        cases.push(match result_window(&mut result, &args) {
            Ok(()) => json!({"input":input,"bytes":result.to_string()}),
            Err(error) => json!({"input":input,"error":error}),
        });
    }
    let recorded: Vec<Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../actors/result-views/tests/oracle.json"
    )))
    .unwrap();
    for (index, (case, known)) in cases.iter().zip(&recorded).enumerate() {
        assert_eq!(case, known, "oracle case {index}");
    }
    assert_eq!(cases.len(), recorded.len());
}
