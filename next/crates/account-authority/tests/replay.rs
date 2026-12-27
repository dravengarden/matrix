//! Recorded cases. The Wasm build has to give the same bytes.
mod common;
use account_authority::{Clock, End, Op, Reported, replay};
use common::*;
use serde_json::{Value, json};

const CASES: &str = include_str!("cases/cases.json");
const RECORDED: &str = include_str!("cases/recorded.json");

#[test]
fn the_recorded_cases_give_the_recorded_bytes() {
    let cases: Vec<Value> = serde_json::from_str(CASES).unwrap();
    let recorded: Vec<String> = serde_json::from_str(RECORDED).unwrap();
    assert!(!cases.is_empty());
    assert_eq!(cases.len(), recorded.len());
    for (case, recorded) in cases.iter().zip(recorded) {
        assert_eq!(replay(&case.to_string()).unwrap(), recorded);
    }
}

#[test]
#[ignore = "it writes the recorded cases anew"]
fn record() {
    let time = Time::default();
    let mut happened = Vec::new();
    let mut happen = |wait: u64, op: Op| {
        time.pass(wait);
        happened.push(json!({ "now": time.now(), "op": op }));
    };
    let admit = |attempt| Op::Admit { attempt };
    happen(0, Op::Open { older: None });
    for step in steps(carried()) {
        happen(SECOND, Op::Handover { number: 1, step });
    }
    happen(SECOND, admit(start("s", 1)));
    happen(15 * SECOND, admit(start("s", 1)));
    happen(0, admit(start("s", 1)));
    let end = End::Written;
    happen(0, Op::Left { end });
    let report = of(&start("s", 1), Reported::Began);
    happen(SECOND, Op::Report { report });
    happen(SECOND, admit(turn("s", 2, 1)));
    let signal = signal("limit");
    happen(SECOND, Op::Signal { signal });
    happen(SECOND, admit(start("t", 3)));
    happen(SECOND, Op::Open { older: None });
    happen(SECOND, Op::Open { older: Some(LOST) });
    let cases = [
        json!({ "policy": policy(), "state": null, "steps": happened }),
        json!({ "policy": policy(), "state": World::new().state(), "steps": [] }),
    ];
    let recorded = cases.each_ref().map(|it| replay(&it.to_string()).unwrap());
    let write = |name: &str, text: String| {
        let path = format!("{}/tests/cases/{name}", env!("CARGO_MANIFEST_DIR"));
        std::fs::write(path, text + "\n").unwrap();
    };
    write("cases.json", serde_json::to_string_pretty(&cases).unwrap());
    write(
        "recorded.json",
        serde_json::to_string_pretty(&recorded).unwrap(),
    );
}

#[test]
fn a_case_that_cannot_be_read_names_the_place() {
    assert!(replay("{}").unwrap_err().contains("policy"));
    let mut bad = policy();
    bad.lease_ms = 0;
    let case = json!({ "policy": bad, "state": null, "steps": [] });
    assert!(replay(&case.to_string()).unwrap_err().contains("lease_ms"));
}
