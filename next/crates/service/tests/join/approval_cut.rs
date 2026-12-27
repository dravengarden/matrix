//! Lose the service after the permission command leaves, before any reply.
use super::*;

fn answer(request: &Value, op: &str) -> Value {
    json!({"tag":"approve","session":SESSION,"operation":op,"request":request,"epoch":1,"sequence":1,"option":"yes"})
}

async fn cut() -> Result<(Lab, Machine, String, Value)> {
    let (lab, link, peer, c, id) = prompt().await?;
    peer.deliver(&link, c, &started(1, &id), 5).unwrap();
    let mut ask = include_str!("../../../machine-wire/tests/data/worker-events.jsonl")
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|x| x["frame"]["event"]["event"] == "permission_request")
        .unwrap();
    ask["frame"]["event"]["tool_call"]["title"] = json!("界".repeat(8192));
    peer.deliver(&link, c, &event(2, ask["frame"]["event"].clone()), 6)
        .unwrap();
    lab.service.recover(7).await?;
    let request = history(&lab.service).await?["items"][0]["state"]["approval"]["request"].clone();
    call(&lab.service, answer(&request, "first-choice")).await?;
    unknown(lab.service.reserve(SESSION)?.unwrap().send(&link).await?);
    assert_eq!(peer.commands()[2]["request_id"], r#""ask""#);
    drop(link);
    let lab = lab.reopen();
    lab.service.recover(8).await?;
    Ok((lab, peer, id, request))
}
fn snapshot(id: &str, pending: bool) -> Value {
    let mut w = worker(2);
    w["state"] = json!("busy");
    w["current_turn_id"] = json!(id);
    if pending {
        w["pending_permissions"] = json!([r#""ask""#]);
    }
    w
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn same_worker_still_asks() -> Result<()> {
    let (lab, peer, id, request) = cut().await?;
    let link = lab.line();
    open(&link, &peer, "return", vec![snapshot(&id, true)]);
    let s = &lab.service;
    s.recover(9).await?;
    let page = history(s).await?;
    let ask = &page["items"][0]["state"]["approval"];
    assert_eq!(ask["request"], request);
    assert_eq!(ask["question"].as_str().unwrap().chars().count(), 8192);
    assert!(ask["reference"].is_string());
    assert!(
        ask["question"]
            .as_str()
            .unwrap()
            .contains("may not have arrived")
    );
    call(s, answer(&request, "first-choice")).await?;
    assert!(s.reserve(SESSION)?.is_none());
    assert_eq!(peer.commands().len(), 3);
    call(s, answer(&request, "second-choice")).await?;
    unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
    let commands = peer.commands();
    assert_eq!(commands.len(), 4);
    assert_eq!(commands[3]["request_id"], commands[2]["request_id"]);
    assert_ne!(commands[3]["command_id"], commands[2]["command_id"]);
    assert!(s.reserve(SESSION)?.is_none());
    assert!(history(s).await?["items"][0]["state"]["approval"].is_null());
    Ok(())
}
// After a Machine restart its first inventory can be empty: the worker attaches later.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_worker_back_after_the_inventory_still_asks() -> Result<()> {
    for pending in [true, false] {
        let (lab, peer, id, request) = cut().await?;
        let link = lab.line();
        let c = open(&link, &peer, "return", vec![]);
        let s = &lab.service;
        s.recover(9).await?;
        assert!(history(s).await?["items"][0]["state"]["approval"].is_null());
        let frame =
            json!({"type":"runtime","frame":{"type":"snapshot","worker":snapshot(&id, pending)}});
        peer.deliver(&link, c, &frame.to_string(), 10).unwrap();
        s.recover(11).await?;
        let state = history(s).await?["items"][0]["state"].clone();
        if !pending {
            assert!(state["approval"].is_null());
            continue;
        }
        assert_eq!(state["approval"]["request"], request);
        call(s, answer(&request, "second-choice")).await?;
        unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
        assert_eq!(peer.commands().len(), 4);
        // A routine snapshot on the same line proves nothing about this answer.
        peer.deliver(&link, c, &frame.to_string(), 12).unwrap();
        s.recover(13).await?;
        assert!(history(s).await?["items"][0]["state"]["approval"].is_null());
        assert!(s.reserve(SESSION)?.is_none());
    }
    Ok(())
}
// The inventory can name a worker that has not reported its state yet.
#[tokio::test]
#[ignore = "staged Pack"]
async fn a_worker_listed_before_its_state_still_asks() -> Result<()> {
    for (pending, launch) in [(true, true), (true, false), (false, true), (false, false)] {
        let (lab, peer, id, request) = cut().await?;
        let link = lab.line();
        let mut bare = worker(0);
        bare["state"] = json!("starting");
        if !launch {
            bare.as_object_mut().unwrap().remove("launch");
        }
        let c = open(&link, &peer, "return", vec![bare.clone()]);
        let s = &lab.service;
        s.recover(9).await?;
        assert!(history(s).await?["items"][0]["state"]["approval"].is_null());
        let deliver = |w: &Value, now| {
            let frame = json!({"type":"runtime","frame":{"type":"snapshot","worker":w}});
            peer.deliver(&link, c, &frame.to_string(), now).unwrap();
        };
        // The Machine may repeat the entry before the worker reports.
        deliver(&bare, 10);
        s.recover(10).await?;
        assert!(history(s).await?["items"][0]["state"]["approval"].is_null());
        let full = snapshot(&id, pending);
        deliver(&full, 11);
        s.recover(11).await?;
        let h = history(s).await?;
        assert!(h["summary"]["issue"].is_null(), "{h}");
        let state = &h["items"][0]["state"];
        assert_eq!(state["tag"], "running");
        assert_eq!(peer.commands().len(), 3, "nothing is sent by itself");
        if !pending {
            assert!(state["approval"].is_null());
            assert!(s.reserve(SESSION)?.is_none());
            continue;
        }
        assert_eq!(state["approval"]["request"], request);
        call(s, answer(&request, "second-choice")).await?;
        unknown(s.reserve(SESSION)?.unwrap().send(&link).await?);
        assert_eq!(peer.commands().len(), 4);
        deliver(&full, 12);
        s.recover(13).await?;
        assert!(history(s).await?["items"][0]["state"]["approval"].is_null());
        assert!(s.reserve(SESSION)?.is_none());
    }
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn worker_closed_question() -> Result<()> {
    let (lab, peer, id, _) = cut().await?;
    let link = lab.line();
    open(&link, &peer, "return", vec![snapshot(&id, false)]);
    lab.service.recover(9).await?;
    let h = history(&lab.service).await?;
    assert!(h["items"][0]["state"]["approval"].is_null());
    assert!(h["summary"]["issue"].is_null());
    assert_eq!(h["summary"]["approvals"], 0);
    assert_eq!(h["summary"]["worker"]["attempt_id"], id);
    assert!(lab.service.reserve(SESSION)?.is_none());
    assert_eq!(peer.commands().len(), 3);
    Ok(())
}
#[tokio::test]
#[ignore = "staged Pack"]
async fn unknown_allows_stop_and_end() -> Result<()> {
    let (lab, peer, id, _) = cut().await?;
    let s = &lab.service;
    let h = history(s).await?;
    assert!(
        h["summary"]["issue"]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("unknown")
    );
    assert_eq!(h["items"][0]["state"]["tag"], "running");
    assert!(h["items"][0]["state"]["approval"].is_null());
    call(
        s,
        json!({"tag":"stop","session":SESSION,"operation":"stop","prompt":"one"}),
    )
    .await?;
    call(
        s,
        json!({"tag":"end_worker","session":SESSION,"operation":"end","attempt_id":id}),
    )
    .await?;
    assert_eq!(peer.commands().len(), 3);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn another_worker_cannot_reopen_the_question() -> Result<()> {
    let (lab, peer, id, _) = cut().await?;
    let link = lab.line();
    let mut w = snapshot(&id, true);
    w["worker_epoch"] = json!("foreign");
    open(&link, &peer, "wrong", vec![w]);
    lab.service.recover(9).await?;
    let h = history(&lab.service).await?;
    assert!(h["items"][0]["state"]["approval"].is_null());
    assert!(lab.service.reserve(SESSION)?.is_none());
    assert_eq!(peer.commands().len(), 3);
    Ok(())
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn later_inventory_closes_reopened_question() -> Result<()> {
    let (lab, peer, id, _) = cut().await?;
    let link = lab.line();
    let c = open(&link, &peer, "pending", vec![snapshot(&id, true)]);
    assert!(history(&lab.service).await?["items"][0]["state"]["approval"].is_object());
    let row = &call(&lab.service, json!({"tag":"list"})).await?["sessions"][0];
    assert_eq!(row["approvals"], 1);
    assert_eq!(row["activity"], "busy");
    link.disconnect(c).unwrap();
    open(&link, &peer, "closed", vec![snapshot(&id, false)]);
    let h = history(&lab.service).await?;
    assert!(h["items"][0]["state"]["approval"].is_null());
    assert!(h["summary"]["issue"].is_null());
    assert_eq!(h["summary"]["approvals"], 0);
    assert_eq!(peer.commands().len(), 3);
    Ok(())
}
