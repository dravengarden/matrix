//! Answers to forms: the shapes of the real worker (src/acp.rs
//! `elicitation_permission`) with every kind of field, across kills.
use super::*;

pub fn form(properties: Value) -> Value {
    json!({"event":"permission_request","request_id":"ask",
        "tool_call":{"toolCallId":"elicitation:ask","title":"Codex needs your input to continue.",
            "_cowboy":{"elicitation":{"sessionId":"native","mode":"form","message":"Codex needs your input to continue.",
                "_meta":{"codex":{"autoResolutionMs":null}},
                "requestedSchema":{"type":"object","properties":properties}}}},
        "options":[{"optionId":"accept","name":"Submit","kind":"allow_once"},
            {"optionId":"decline","name":"Decline","kind":"reject_once"}]})
}
fn single() -> Value {
    json!({"q1":{"type":"string","title":"Which?","oneOf":[{"const":"SQLite","title":"SQLite"},{"const":"Files","title":"Files"}]}})
}
fn answer(op: &str, content: &str) -> Value {
    json!({"tag":"approve","session":SESSION,"operation":op,"request":machine_link::question_key("ask"),
        "epoch":1,"sequence":1,"option":"accept","answer":content})
}
async fn asked(event_: Value) -> Result<(Lab, Line, Machine)> {
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    peer.deliver(&link, c, &event(2, event_), 6).unwrap();
    lab.service.recover(7).await?;
    Ok((lab, link, peer))
}
fn sent(peer: &Machine) -> Vec<Value> {
    peer.commands()
        .into_iter()
        .filter(|c| c["command"] == "permission")
        .map(|c| c["option_id"].clone())
        .collect()
}
async fn refusal(s: &Joined, body: Value) -> Result<String> {
    let (status, reply) = post(s, body).await?;
    assert!(!status.is_success(), "{reply:?}");
    Ok(serde_json::to_string(&reply)?)
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn every_form_arrives_once_with_its_content() -> Result<()> {
    let long = format!(r#"{{"q1":"{}"}}"#, "界".repeat(8192 - 9));
    for (fields, content) in [
        (single(), r#"{"q1":"SQLite"}"#),
        (
            json!({"q":{"type":"array","items":{"anyOf":[{"const":"1"},{"const":"2"}]}}}),
            r#"{"q":["1","2"]}"#,
        ),
        (
            json!({"note":{"type":"string"}}),
            r#"{"note":"two\nlines: \"x\" 界"}"#,
        ),
        (json!({"note":{"type":"string"}}), &long),
        (
            json!({"q1":{"type":"string","enum":["1"]},"q1_other":{"type":"string"},"q2":{"type":"array","items":{"enum":["a"]}},"n":{"type":"integer"},"b":{"type":"boolean"}}),
            r#"{"q1":"1","q1_other":"note","q2":["a"],"n":3,"b":true}"#,
        ),
        (json!({}), "{}"),
    ] {
        let (lab, link, peer) = asked(form(fields)).await?;
        let s = &lab.service;
        call(s, answer("a", content)).await?;
        call(s, answer("a", content)).await?;
        unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
        assert!(s.reserve(SESSION)?.is_none());
        call(s, answer("a", content)).await?;
        assert!(
            refusal(s, answer("b", content))
                .await?
                .contains("stale approval")
        );
        assert!(s.reserve(SESSION)?.is_none());
        assert_eq!(sent(&peer), [json!(format!("accept:{content}"))]);
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn a_kill_neither_loses_nor_repeats_an_answer() -> Result<()> {
    let content = r#"{"q1":"SQLite"}"#;
    // Killed after the commit, before the attempt.
    let (lab, link, peer) = asked(form(single())).await?;
    call(&lab.service, answer("a", content)).await?;
    let text = calls::refusal(&lab.root.path().join("db"))?.unwrap_or_default();
    assert!(
        text.contains("reach its worker before rollback for n-a"),
        "{text}"
    );
    drop(link);
    let lab = lab.reopen();
    let s = &lab.service;
    s.recover(8).await?;
    assert!(
        refusal(s, answer("a", r#"{"q1":"Files"}"#))
            .await?
            .contains("operation conflict")
    );
    let mut plain = answer("a", content);
    plain.as_object_mut().unwrap().remove("answer");
    assert!(refusal(s, plain).await?.contains("operation conflict"));
    let link = lab.line();
    let mut w = worker(2);
    w["state"] = json!("busy");
    w["current_turn_id"] = json!(history(s).await?["summary"]["worker"]["attempt_id"]);
    w["pending_permissions"] = json!(["ask"]);
    open(&link, &peer, "return", vec![w.clone()]);
    s.recover(9).await?;
    unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
    assert_eq!(calls::refusal(&lab.root.path().join("db"))?, None);
    // Killed after the write, before any reply. The worker holds the answer.
    drop(link);
    let lab = lab.reopen();
    let s = &lab.service;
    s.recover(10).await?;
    let link = lab.line();
    w["pending_permissions"] = json!([]);
    open(&link, &peer, "again", vec![w]);
    s.recover(11).await?;
    call(s, answer("a", content)).await?;
    assert!(s.reserve(SESSION)?.is_none());
    assert_eq!(sent(&peer), [json!(format!("accept:{content}"))]);
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn an_answer_needs_a_person_and_an_open_form() -> Result<()> {
    use service::http::Backend;
    let (lab, link, peer) = asked(form(single())).await?;
    let s = &lab.service;
    let content = r#"{"q1":"SQLite"}"#;
    let agent = s
        .execute(
            Caller::AgentSession {
                session: SESSION.into(),
            },
            serde_json::from_value(answer("agent", content))?,
        )
        .await;
    assert!(agent.is_err());
    let mut decline = answer("d", content);
    decline["option"] = json!("decline");
    assert!(
        refusal(s, decline)
            .await?
            .contains("only possible with accept")
    );
    for bad in ["[1]", "{", "{}{}"] {
        assert!(
            refusal(s, answer("bad", bad))
                .await?
                .contains("one JSON object")
        );
    }
    let large = format!(r#"{{"q1":"{}"}}"#, "x".repeat(8192));
    assert!(refusal(s, answer("large", &large)).await?.contains("8192"));
    for (field, value) in [
        ("sequence", json!(2)),
        ("epoch", json!(2)),
        ("request", json!("other")),
    ] {
        let mut wrong = answer("wrong", content);
        wrong[field] = value;
        assert!(refusal(s, wrong).await?.contains("stale approval"));
    }
    assert!(s.reserve(SESSION)?.is_none());
    let mut decline = answer("no", content);
    decline["option"] = json!("decline");
    decline.as_object_mut().unwrap().remove("answer");
    call(s, decline).await?;
    unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
    assert_eq!(sent(&peer), ["decline"]);

    for (ask, reason) in [
        (
            form(json!({"key":{"type":"string","_meta":{"codex":{"isSecret":true}}}})),
            "secret input is not supported",
        ),
        (
            json!({"event":"permission_request","request_id":"ask","tool_call":{"title":"Run?"},
                "options":[{"optionId":"accept","kind":"allow_once"}]}),
            "takes no answer",
        ),
    ] {
        let (lab, _link, peer) = asked(ask).await?;
        assert!(
            refusal(&lab.service, answer("a", content))
                .await?
                .contains(reason)
        );
        assert!(lab.service.reserve(SESSION)?.is_none());
        assert!(sent(&peer).is_empty());
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn real_approval_options_arrive_unchanged() -> Result<()> {
    // codex-acp 2.16.1 src/permissions/option-ids.ts
    for option in [
        "allow_once",
        "allow_for_session",
        "decline",
        "cancel",
        "accept_execpolicy_amendment",
        "apply_network_policy_amendment:0",
        "allow_permissions_turn",
        "allow_permissions_turn_strict_auto_review",
        "allow_permissions_session",
        "reject_permissions",
        "allow_session",
        "allow_always",
        "implement_plan",
        "revise_plan",
    ] {
        let (lab, link, peer) = asked(json!({"event":"permission_request","request_id":"ask",
            "tool_call":{"toolCallId":"c","title":"Run?","kind":"execute"},
            "options":[{"optionId":option,"name":"x","kind":"allow_once"},{"optionId":"other"}]}))
        .await?;
        let mut choice = answer("a", "{}");
        choice["option"] = json!(option);
        choice.as_object_mut().unwrap().remove("answer");
        call(&lab.service, choice).await?;
        unknown(lab.service.reserve(SESSION)?.unwrap().send(&link).await?);
        assert_eq!(sent(&peer), [option]);
    }
    Ok(())
}

#[tasks::test]
#[ignore = "staged Pack"]
async fn sidebar_tells_questions_from_approvals() -> Result<()> {
    for (tool, question) in [
        (form(single())["tool_call"].clone(), true),
        (
            json!({"title":"Choose","rawInput":{"question":"Which?","options":[]}}),
            true,
        ),
        (json!({"title":"Approve"}), false),
    ] {
        let mut request = form(single());
        request["tool_call"] = tool;
        let (lab, _link, _peer) = asked(request).await?;
        let row = &history(&lab.service).await?["summary"];
        assert_eq!(row["questions"], u64::from(question));
        assert_eq!(row["approvals"], u64::from(!question));
    }
    Ok(())
}
