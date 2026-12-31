use machine_wire::*;
use serde_json::{Value, json};

const TURN: &str = include_str!("../../../fixtures/machine-wire/turn.tsv");

fn value(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn recorded_and_supplemental_frames_round_trip() {
    for (name, frames) in [
        ("turn", TURN),
        (
            "account",
            include_str!("../../../fixtures/machine-wire/account.tsv"),
        ),
        (
            "installation",
            include_str!("../../../fixtures/machine-wire/installation.tsv"),
        ),
        (
            "refusal",
            include_str!("../../../fixtures/machine-wire/refusal.tsv"),
        ),
    ] {
        assert!(!frames.is_empty());
        for (i, line) in frames.lines().enumerate() {
            let (sender, text) = line.split_once('\t').unwrap();
            let peer = match sender {
                "machine" => FromPeer::Machine,
                "controller" => FromPeer::Controller,
                _ => panic!("bad sender"),
            };
            let frame =
                decode_from(peer, text).unwrap_or_else(|e| panic!("{name} line {} {e:?}", i + 1));
            let output = encode(&frame).unwrap();
            assert_eq!(value(text), value(&output), "{name} line {}", i + 1);
            assert_eq!(frame, decode(&output).unwrap());
        }
    }
}

#[test]
fn sender_matters() {
    for line in TURN.lines() {
        let (sender, text) = line.split_once('\t').unwrap();
        let wrong = if sender == "machine" {
            FromPeer::Controller
        } else {
            FromPeer::Machine
        };
        if value(text)["frame"]["type"] != "heartbeat" {
            assert_eq!(decode_from(wrong, text).unwrap_err().rule, Rule::Direction);
        }
    }
}

#[test]
fn enrollment_is_an_object() {
    let request = include_str!("../../../fixtures/machine-wire/enroll-request.json");
    let response = include_str!("../../../fixtures/machine-wire/enroll-response.json");
    assert_eq!(
        serde_json::to_value(decode_enroll_request(request).unwrap()).unwrap(),
        value(request)
    );
    assert_eq!(
        serde_json::to_value(decode_enroll_response(response).unwrap()).unwrap(),
        value(response)
    );
    assert!(decode_enroll_request(r#"["token","key","encryption"]"#).is_err());
    assert!(decode_enroll_response(request).is_err());
}

fn reject(text: &str, rule: Rule) {
    let err = decode(text).unwrap_err();
    assert_eq!(err.rule, rule);
    assert!(std::ptr::eq(text, err.raw));
    assert!(!format!("{err:?}").contains("private"));
}

#[test]
fn unknown_shapes_stay_intact_and_private() {
    for text in [
        r#" {"type":"future","private":"value"} "#,
        r#"{"type":"heartbeat","sent_at_ms":0,"private":true}"#,
        r#"{"type":"heartbeat","sent_at_ms":"0"}"#,
        r#"{"type":"heartbeat"}"#,
        r#"{"type":"heartbeat","sent_at_ms":0} {}"#,
        r#"{"type":"runtime","frame":{"type":"worker_event","session_id":"s","worker_epoch":"e","runtime_seq":1,"event":{"event":"error","message":"private","extra":0}}}"#,
        r#"{"type":"runtime","frame":{"type":"worker_event","session_id":"s","worker_epoch":"e","runtime_seq":1,"event":{"event":" ","message":"private"}}}"#,
    ] {
        reject(text, Rule::Shape);
    }
}

#[test]
fn no_duplicate_keys_in_opaque_content() {
    let text = r#"{"type":"runtime","frame":{"type":"worker_event","session_id":"s","worker_epoch":"e","runtime_seq":1,"event":{"event":"update","update":{"x":1,"\u0078":2}}}}"#;
    reject(text, Rule::Shape);
}

fn sample(kind: &str) -> Value {
    TURN.lines()
        .map(|l| value(l.split_once('\t').unwrap().1))
        .find(|v| v["type"] == kind)
        .unwrap()
}

#[test]
fn only_version_81_and_no_component_updates() {
    let mut welcome = sample("welcome");
    welcome["protocol"] = json!(80);
    reject(&welcome.to_string(), Rule::Protocol);
    welcome["protocol"] = json!(81);
    welcome["desired_components"] = json!([null]);
    reject(&welcome.to_string(), Rule::Shape);
    let mut hello = sample("hello");
    hello["hello"]["max_protocol"] = json!(82);
    reject(&hello.to_string(), Rule::Protocol);
    hello["hello"]["max_protocol"] = json!(81);
    hello["hello"]["max_runtime_protocol"] = json!(12);
    reject(&hello.to_string(), Rule::Protocol);
}

#[test]
fn proof_required_in_both_directions_of_codec() {
    let mut hello = sample("hello");
    hello["hello"]["challenge_signature"] = json!("");
    reject(&hello.to_string(), Rule::MissingProof);
    let unchecked: MachineFrame = serde_json::from_value(hello).unwrap();
    assert_eq!(encode(&unchecked), Err(Rule::MissingProof));
}

#[test]
fn no_zero_sequence() {
    let text = TURN
        .lines()
        .find(|s| s.contains("worker_event"))
        .unwrap()
        .split_once('\t')
        .unwrap()
        .1;
    let mut frame = value(text);
    frame["frame"]["runtime_seq"] = json!(0);
    reject(&frame.to_string(), Rule::InvalidSequence);
}

#[test]
fn bounded_text_and_tree() {
    let mut text = sample("heartbeat").to_string();
    text.push_str(&" ".repeat(MAX_FRAME_BYTES - text.len()));
    decode(&text).unwrap();
    text.push(' ');
    reject(&text, Rule::Size);
    reject(
        &format!(
            "{{\"type\":\"future\",\"data\":[{}0]}}",
            "0,".repeat(262_144)
        ),
        Rule::Size,
    );
    reject(
        &format!("{{\"data\":{}0{}}}", "[".repeat(65), "]".repeat(65)),
        Rule::Size,
    );
}

#[test]
fn only_the_named_value_may_be_beyond_the_limits() {
    let deep = format!("{}0{}", "[".repeat(5000), "]".repeat(5000));
    let call = |extra: &str, action: &str| {
        format!(
            r#"{{"type":"event","event":{{"event":"managed_call","request_id":"r",{extra}"grant":{{"grant_id":"g","parent_session_id":"n-a"}},"action":{action}}}}}"#
        )
    };
    let found = oversized_call(&call("", &deep)).expect("refusable");
    let MachineEvent::ManagedCall {
        request_id, action, ..
    } = found
    else {
        panic!("another event")
    };
    assert_eq!((request_id.as_str(), action), ("r", Value::Null));
    // A second action, an unknown field or a deep neighbour is no such call.
    for extra in [
        format!(r#""action":{deep},"#),
        r#""action":1,"#.into(),
        format!(r#""more":{deep},"#),
    ] {
        assert!(
            oversized_call(&call(&extra, &deep)).is_none(),
            "{:.40}",
            extra
        );
    }
    assert!(oversized_call(&deep).is_none());
    let long = call("", &format!("\"{}\"", " ".repeat(MAX_FRAME_BYTES)));
    assert!(oversized_call(&long).is_none());
}

#[test]
fn resident_reports_unavailable_background_commands_after_welcome() {
    let text = r#"{"type":"event","event":{"event":"background_command_capability","capability":{"ready":false,"max_concurrent":0},"observed_at_ms":1}}"#;
    let frame = decode_from(FromPeer::Machine, text).unwrap();
    assert_eq!(value(text), value(&encode(&frame).unwrap()));
    reject(&text.replace("max_concurrent", "extra"), Rule::Shape);
}

#[test]
fn resident_reports_resources_with_heartbeat() {
    let text = r#"{"type":"event","event":{"event":"host_resources","observed_at_ms":1,"resources":{"memory_total_bytes":1,"memory_available_bytes":0,"swap_total_bytes":0,"swap_free_bytes":0,"load_1m_milli":0,"cpu_count":1,"disk_total_bytes":1,"disk_available_bytes":0,"uptime_seconds":3}}}"#;
    let frame = decode_from(FromPeer::Machine, text).unwrap();
    assert_eq!(value(text), value(&encode(&frame).unwrap()));
    reject(&text.replace("cpu_count", "extra"), Rule::Shape);
}
