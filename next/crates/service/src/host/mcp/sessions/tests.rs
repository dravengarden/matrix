//! Differential fixture. The request corpus is also run by the legacy
//! session_reads tests against their Hub, with its generated draft id.
use super::*;
use crate::{
    host::mcp::{Policy, enter},
    join::Joined,
};
use anyhow::Result;
use ledger::Journal;

fn fixture() -> Result<(tempfile::TempDir, Door)> {
    fixture_of("mine")
}

/// The door of the worker of n-parent; `holder` has the draft and the frame.
pub(in crate::host::mcp) fn fixture_of(holder: &str) -> Result<(tempfile::TempDir, Door)> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let worker: Session = serde_json::from_value(json!({
        "account":"test","epoch":1,"worker":"worker","launch":{
            "session_id":"n-parent","provider":"codex","provider_account_id":"default",
            "provider_version":"1","provider_generation_digest":"test","cwd":"/fixture",
            "system":false,"generation":"test","adopt_only":false
        }
    }))?;
    let view = View::new(worker.clone()).map_err(|_| anyhow::anyhow!("fixture"))?;
    db.write_with(|tx|{
        for (id,owner) in [("n-parent","me"),("mine","me"),("foreign","other")]{
            tx.execute("INSERT INTO service_sessions VALUES(?,?)",(id,serde_json::to_vec(&json!({"owner":{"Person":owner},"provider":"codex","creation":"start","digest":"test"}))?))?;
        }
        tx.execute("INSERT INTO link_views VALUES('n-parent',?)",[serde_json::to_vec(&view)?])?;
        tx.execute("INSERT INTO service_drafts VALUES(?,'q2',1,?)",(holder,serde_json::to_vec(&json!({"text":"other session draft","content":null}))?))?;
        tx.execute("INSERT INTO service_projects(session,machine,root,cwd) VALUES(?,'fixture','/fixture','/fixture')",[holder])?;
        tx.execute("INSERT INTO transcript_heads VALUES(?,'w',1,1,1,0)",[holder])?;
        frame_of(tx,holder,1,json!({"event":"update","cmid":"private","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"other session reply"}}}))?;
        Ok(())
    })?;
    Ok((
        dir,
        Door {
            wait_ms: None,
            root: Joined::new(db, Default::default(), "test".into()),
            policy: Policy {
                mode: Mode::Tasks,
                limits: Default::default(),
            },
            binding: worker,
            peers: Default::default(),
            sources: Default::default(),
            machine: "fixture".into(),
            programs: false,
            docs: false,
            selection: false,
        },
    ))
}

fn frame(tx: &Transaction<'_>, seq: u64, event: Value) -> Result<()> {
    frame_of(tx, "mine", seq, event)
}

pub(in crate::host::mcp) fn frame_of(
    tx: &Transaction<'_>,
    id: &str,
    seq: u64,
    event: Value,
) -> Result<()> {
    let raw = json!({"frame":{"type":"worker_event","session_id":id,"event":event}});
    tx.execute(
        "INSERT INTO transcript_events VALUES(?,'w',?,?)",
        (id, seq, raw.to_string()),
    )?;
    tx.execute(
        "INSERT INTO service_frames VALUES(?1,?2,'w',?2,0,NULL)",
        (id, seq),
    )?;
    Ok(())
}

pub(in crate::host::mcp) async fn invoke(door: &Door, action: &str, args: Value) -> Value {
    enter(
        door.clone(),
        json!({"kind":"agent_invoke","action":action,"arguments":args}),
    )
    .await
}

#[tokio::test]
async fn binding_and_owner_gate_every_target_before_reading() -> Result<()> {
    let (_dir, mut door) = fixture()?;
    for op in FAMILY.operations {
        if *op == "sessions.list" {
            continue;
        }
        let mut args = match *op {
            "sessions.info" | "sessions.usage" => json!({"id":"foreign"}),
            "sessions.event" => json!({"session_id":"foreign","seq":1}),
            "sessions.search" => json!({"session_id":"foreign","query":"reply"}),
            "sessions.message" => json!({"session_id":"foreign","id":"draft"}),
            _ => json!({"session_id":"foreign"}),
        };
        let hidden = invoke(&door, op, args.clone()).await;
        assert_eq!(hidden["error"]["code"], "not_found", "{op}: {hidden}");
        let key = if args["session_id"].is_null() {
            "id"
        } else {
            "session_id"
        };
        args[key] = json!("absent");
        assert_eq!(
            invoke(&door, op, args)
                .await
                .to_string()
                .replace("absent", "foreign"),
            hidden.to_string()
        );
    }
    let page = invoke(&door, "sessions.list", json!({"limit":1})).await;
    assert_eq!(page["value"]["next"], "mine", "{page}");
    // Muting silences the devices, and an open issue asks the person to look.
    // Neither hides the target or the caller.
    door.root.journal().write_with(|tx| {
        tx.execute("INSERT INTO service_muted VALUES('mine'),('n-parent')", [])?;
        for (issue, id) in ["mine", "n-parent"].into_iter().enumerate() {
            tx.execute(
                "INSERT INTO service_unbound VALUES(?,?,'w',1)",
                (issue + 1, id),
            )?;
            tx.execute(
                "INSERT INTO service_answer_refusals(session,worker,position) VALUES(?,'w',1)",
                [id],
            )?;
        }
        Ok(())
    })?;
    let page = invoke(&door, "sessions.list", json!({})).await;
    let ids: Vec<_> = (page["value"]["sessions"].as_array().unwrap().iter())
        .map(|session| &session["id"])
        .collect();
    assert_eq!(ids, ["mine", "n-parent"], "{page}");
    let read = invoke(&door, "sessions.history", json!({"session_id":"mine"})).await;
    assert_eq!(read["state"], "ok", "{read}");
    door.root.journal().write_with(|tx| {
        tx.execute("INSERT INTO service_trash VALUES('mine',1)", [])?;
        Ok(())
    })?;
    assert_eq!(
        invoke(&door, "sessions.history", json!({"session_id":"mine"})).await["error"]["code"],
        "not_found"
    );
    door.binding.epoch += 1;
    assert_eq!(
        invoke(&door, "sessions.list", json!({})).await["error"]["code"],
        "not_found"
    );
    door.binding.epoch -= 1;
    door.policy.mode = Mode::List;
    assert_eq!(
        invoke(&door, "sessions.list", json!({})).await["state"],
        "error"
    );
    Ok(())
}

#[tokio::test]
async fn event_selection_and_search_cannot_reveal_private_frames() -> Result<()> {
    let (_dir, door) = fixture()?;
    door.root.journal().write_with(|tx| {
        frame(
            tx,
            2,
            json!({"event":"turn_started","command_id":"private","turn_id":"private"}),
        )?;
        frame(
            tx,
            3,
            json!({"event":"turn_ended","turn_id":"private","stop_reason":"done"}),
        )
    })?;
    let search = invoke(
        &door,
        "sessions.search",
        json!({"session_id":"mine","query":"private"}),
    )
    .await;
    assert_eq!(search["value"]["matches"], json!([]), "{search}");
    assert_eq!(
        invoke(
            &door,
            "sessions.event",
            json!({"session_id":"mine","seq":1})
        )
        .await["error"]["code"],
        "not_found"
    );
    let page = invoke(
        &door,
        "sessions.events",
        json!({"session_id":"mine","before":3,"limit":1}),
    )
    .await;
    assert_eq!(page["value"]["next"], json!({"before":2}), "{page}");
    let last = invoke(
        &door,
        "sessions.events",
        json!({"session_id":"mine","after":1}),
    )
    .await;
    assert_eq!(last["value"]["items"][0]["kind"], "turn_end");
    Ok(())
}

#[tokio::test]
async fn queue_reads_follow_committed_order_and_replacement() -> Result<()> {
    let (_dir, door) = fixture()?;
    let mut db = door.root.journal().clone();
    for (i, (op, payload)) in [
        ("a", json!({"prompt":{"text":"one"}})),
        ("b", json!({"prompt":{"text":"two"}})),
        (
            "edit",
            json!({"tag":"replace","by":"person","prompt":"a","text":"edited"}),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let state = json!({"cursor":{"queue":if i==0{vec!["a"]}else{vec!["b","a"]}}});
        let turn = serde_json::from_value(
            json!({"actor":"session:mine","input_id":format!("command:{op}"),"source_pos":i+1,"expected_rev":i,"proposal":{"answer":{"tag":"accepted"},"state":state.to_string(),"log":[],"messages":[],"timers":[],"effects":[]}}),
        )?;
        let input = serde_json::from_value(json!({"tag":"message","payload":payload.to_string()}))?;
        db.command_with(turn, &input, |tx| {
            if op == "edit" {
                tx.execute(
                    "INSERT INTO service_replacements VALUES('mine','command:a','command:edit')",
                    [],
                )?;
            }
            Ok(())
        })?;
    }
    let queue = invoke(
        &door,
        "sessions.queue",
        json!({"session_id":"mine","after":"b"}),
    )
    .await;
    assert_eq!(queue["value"][0]["text"], "edited", "{queue}");
    let message = invoke(
        &door,
        "sessions.message",
        json!({"session_id":"mine","id":"b"}),
    )
    .await;
    assert_eq!(message["value"]["text"], "two", "{message}");
    Ok(())
}

// main.json is the result of running requests.json through main 444e09200a
// session_reads::{list,read}, event_reads::transcript and errors::call_error.
// The Hub fixture has no store. Here every published frame is durable.
#[tokio::test]
async fn same_requests_as_main() -> Result<()> {
    let (_dir, door) = fixture()?;
    let requests: Vec<(String, Value)> = serde_json::from_str(include_str!("requests.json"))?;
    let answers: Vec<Value> = serde_json::from_str(include_str!("main.json"))?;
    assert_eq!(requests.len(), answers.len());
    for ((op, args), mut expected) in requests.into_iter().zip(answers) {
        let actual = invoke(&door, &op, args.clone()).await;
        if expected.get("Err").is_some() {
            let mut error = actual["error"].clone();
            assert_eq!(error["admission"], "not_submitted", "{op} {actual}");
            error.as_object_mut().unwrap().remove("admission");
            assert_eq!(error, expected["Err"], "{op} {args}");
        } else {
            if expected["Ok"]["source"] == "memory" {
                expected["Ok"]["source"] = json!("durable")
            }
            assert_eq!(actual["value"], expected["Ok"], "{op} {args} {actual}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn clear_is_a_boundary_for_usage_and_for_every_transcript_read() -> Result<()> {
    let (_dir, door) = fixture()?;
    let db = door.root.journal();
    db.write_with(|tx|{
        frame(tx,2,json!({"event":"context_usage","used":34,"size":100,"raw":{"cost":4},"private":"hidden"}))?;
        tx.execute("UPDATE service_frames SET kind='context_usage' WHERE position=2",[])?;
        Ok(())
    })?;
    let usage = invoke(&door, "sessions.usage", json!({"id":"mine"})).await;
    assert_eq!(usage["value"]["context"], json!({"used":34,"size":100}));
    assert_eq!(usage["value"]["usage"]["raw"]["cost"], 4);
    assert!(!usage.to_string().contains("hidden"));
    db.write_with(|tx| {
        tx.execute("INSERT INTO service_cleared VALUES('mine',1,2,1)", [])?;
        Ok(())
    })?;
    for op in ["sessions.events", "sessions.history"] {
        let page = invoke(&door, op, json!({"session_id":"mine"})).await;
        assert_eq!(page["value"]["items"], json!([]));
    }
    let search = invoke(
        &door,
        "sessions.search",
        json!({"session_id":"mine","query":"reply"}),
    )
    .await;
    assert_eq!(search["value"]["matches"], json!([]));
    assert_eq!(
        invoke(
            &door,
            "sessions.event",
            json!({"session_id":"mine","seq":0})
        )
        .await["error"]["code"],
        "not_found"
    );
    assert_eq!(
        invoke(&door, "sessions.usage", json!({"id":"mine"})).await["value"]["usage"],
        Value::Null
    );
    Ok(())
}

#[tokio::test]
async fn a_deep_event_refuses_no_read() -> Result<()> {
    let (_dir, door) = fixture()?;
    let deep = (0..200).fold(json!("widget"), |v, _| json!([v]));
    door.root.journal().write_with(|tx| {
        frame(
            tx,
            2,
            json!({"event":"update","update":{"sessionUpdate":"tool_call","rawInput":deep}}),
        )?;
        frame(
            tx,
            3,
            json!({"event":"context_usage","used":1,"size":2,"raw":deep}),
        )?;
        tx.execute(
            "UPDATE service_frames SET kind='context_usage' WHERE position=3",
            [],
        )?;
        Ok(())
    })?;
    for (op, args) in [
        ("sessions.events", json!({"session_id":"mine"})),
        ("sessions.history", json!({"session_id":"mine"})),
        (
            "sessions.search",
            json!({"session_id":"mine","query":"reply"}),
        ),
        ("sessions.usage", json!({"id":"mine"})),
    ] {
        let read = invoke(&door, op, args).await;
        assert_eq!(read["state"], "ok", "{op} {read}");
    }
    Ok(())
}
