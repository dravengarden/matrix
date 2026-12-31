//! Local, pinned image generation only. Preparation cannot start a worker.
use super::*;
use calls::images::{self, Pin};
use machine_wire::{PluginInstallationState, ProviderMaterializationState, execution as ex};

pub(super) fn available(d: &Door) -> bool {
    let l = &d.binding.launch;
    l.provider == "codex"
        && !l.system
        && l.execution_binding.is_none()
        && d.sources
            .image_generations
            .contains(&l.provider_generation_digest)
        && d.peers
            .upgrade()
            .and_then(|m| m.extension_inventory(&d.machine))
            .is_some_and(|(_, rows)| {
                rows.into_iter().any(|p| {
                    p.generation_digest == l.provider_generation_digest
                        && p.plugin_kind == machine_wire::PluginKind::AgentProvider
                        && p.state == PluginInstallationState::Active
                        && p.materialization_state == ProviderMaterializationState::Current
                })
            })
}
pub(super) fn requested(args: &Value) -> bool {
    args["capability"] == "image.generate" || args["purpose"] == "image_generate"
}
pub(super) fn capability(d: &Door, args: &Value) -> Value {
    if args.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !matches!(k.as_str(), "capability" | "if_revision"))
    }) {
        return no("invalid_argument");
    }
    if !available(d) {
        return no("unsupported_capability");
    }
    let rev = &d.binding.launch.provider_generation_digest;
    if args["if_revision"] == *rev {
        return ok(json!({"revision":rev,"unchanged":true}));
    }
    ok(json!({"revision":rev,"capability":"image.generate","available":true,"providers":["codex"]}))
}
fn parse(mut args: Value, op: &str) -> Result<calls::managed::Start, Value> {
    if !requested(&args)
        || args.as_object().is_none_or(|a| {
            a.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "provider" | "instruction" | "title" | "notify" | "purpose" | "capability"
                )
            })
        })
        || (args.get("purpose").is_some() && args.get("capability").is_some())
        || args
            .get("provider")
            .is_some_and(|v| v != "codex" && v != "auto")
    {
        return Err(no("invalid_argument"));
    }
    args.as_object_mut().unwrap().remove("capability");
    args["purpose"] = json!("analysis");
    args["provider"] = json!("codex");
    let mut start = input::parse("calls.start", args, op).map_err(|e| e.value())?;
    start.purpose = "image_generate".into();
    Ok(start)
}
pub(super) async fn start(d: &Door, args: Value, op: String) -> Value {
    if !available(d) {
        return no("unsupported_capability");
    }
    let mut start = match parse(args.clone(), &op) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let parent = &d.binding.launch.session_id;
    // On this Machine preparation replaces a child's snapshot. Serialize
    // receipt lookup through admission so duplicate starts cannot replace it.
    let Ok(_guard) = d.sources.image_preparation.try_lock() else {
        return json!({"schema":1,"state":"error","error":{"code":"image_preparation_busy","admission":"unknown"}});
    };
    let hash = images::operation(&args, start.notify);
    match images::replay(&d.root, parent, &op, &hash) {
        Ok(Some(v)) => return ok(v),
        Err(_) => return no("operation_conflict"),
        _ => {}
    }
    let Ok(round) = images::prepare(&d.root, &d.binding, &d.machine, &op) else {
        return no("image_unavailable");
    };
    let Some(m) = d.peers.upgrade() else {
        return no("machine_unavailable");
    };
    let action = ex::Action::PrepareManagedRound {
        round: Box::new(round.clone()),
    };
    let Ok(ex::Response::ManagedRound { prepared }) =
        m.link(&d.machine).image_round(&d.binding, action).await
    else {
        return no("image_preparation_failed");
    };
    let b = ex::ImageChild {
        schema: 1,
        phase: "managed_child".into(),
        machine_id: d.machine.clone(),
        workspace_id: round.workspace_id,
        session_id: round.child_session_id,
        parent_session_id: parent.clone(),
        cwd: prepared.cwd,
        profile: ex::ImageProfile::ImageV1,
    };
    let expected_suffix = format!("/managed/{}/workspace", b.session_id);
    if !b.cwd.ends_with(&expected_suffix)
        || !prepared.files.is_empty()
        || !b.accepts(&b.session_id, &d.machine, &b.cwd)
        || !available(d)
        || !m.link(&d.machine).calls_open(&d.binding)
    {
        return no("image_preparation_failed");
    }
    start.image = Some(Pin {
        binding: b,
        generation: d.binding.launch.provider_generation_digest.clone(),
        account: d.binding.account.clone(),
    });
    api::finish(
        d,
        calls::managed::start(
            &d.root,
            parent,
            start,
            "calls.start",
            args,
            op,
            d.policy.limits,
        )
        .await,
    )
}

#[test]
fn image_call_cannot_become_a_review_or_use_another_context() {
    let mut args = json!({"capability":"image.generate","instruction":"paint","notify":true});
    let q = parse(args.clone(), "op").unwrap();
    assert_eq!(q.purpose, "image_generate");
    assert_eq!(q.provider, "codex");
    assert!(q.notify);
    for k in [
        "files",
        "root",
        "child_session_id",
        "risk",
        "purpose",
        "provider",
    ] {
        args[k] = json!("other");
        assert!(parse(args.clone(), "op").is_err());
        args.as_object_mut().unwrap().remove(k);
    }
}
pub(super) async fn deliver(d: &Door, mut value: Value, operation: Option<&str>) -> Value {
    // Read programs carry no operation. A resumed read must not deliver files.
    if operation.is_none() {
        return ok(value);
    }
    if !available(d) {
        return no("unsupported_capability");
    }
    let Some(id) = value["call_id"].as_str() else {
        return no("not_found");
    };
    let batch = match images::batch(&d.root, &d.binding, id) {
        Ok(b) => b,
        Err(e) => {
            let mut v = json!({"schema":1,"state":"error","call_id":id,"error":{"code":"image_unavailable","admission":"accepted"}});
            if let Ok(q) = serde_json::from_str::<Value>(&e.to_string())
                && q["type"] == "usageLimitExceeded"
            {
                v["native_failure"] = q;
            }
            return v;
        }
    };
    let Some(peers) = d.peers.upgrade() else {
        return no("machine_unavailable");
    };
    if d.machine != batch.pin.binding.machine_id || batch.pin.account != d.binding.account {
        return no("machine_unavailable");
    }
    let mut paths = vec![];
    for item in &batch.items {
        let action = ex::Action::DeliverManagedArtifact {
            delivery: Box::new(item.clone()),
        };
        let Ok(ex::Response::ManagedArtifact { path }) =
            peers.link(&d.machine).image_round(&d.binding, action).await
        else {
            return json!({"schema":1,"state":"error","call_id":id,"error":{"code":"delivery_unknown","admission":"accepted"}});
        };
        paths.push(path);
    }
    match images::delivered(&d.root, &d.binding, &batch, paths) {
        Ok(records) => {
            value["result"] = json!({"artifacts":records});
            value["state"] = json!("completed");
            ok(value)
        }
        Err(_) => {
            json!({"schema":1,"state":"error","call_id":id,"error":{"code":"delivery_unknown","admission":"accepted"}})
        }
    }
}

#[tokio::test]
async fn image_round_delivery_belongs_to_this_call_and_replay_returns_only_references()
-> anyhow::Result<()> {
    use crate::host::mcp::sessions::tests::{fixture_of, frame_of};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let (_dir, d) = fixture_of("mine")?;
    assert!(!available(&d));
    let pin = Pin {
        binding: ex::ImageChild {
            schema: 1,
            phase: "managed_child".into(),
            session_id: "mine".into(),
            parent_session_id: "n-parent".into(),
            machine_id: "fixture".into(),
            workspace_id: "demo".into(),
            cwd: "/managed/mine/workspace".into(),
            profile: ex::ImageProfile::ImageV1,
        },
        account: "test".into(),
        generation: "test".into(),
    };
    let mut png_data = vec![];
    {
        let mut enc = png::Encoder::new(&mut png_data, 1, 1);
        enc.set_color(png::ColorType::Rgb);
        enc.write_header()?.write_image_data(&[0, 1, 2])?;
    }
    let data = STANDARD.encode(&png_data);
    d.root.journal().write_with(|tx|{
        tx.execute_batch("INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms,state,ended_ms,notice_text,notice)
            VALUES('c','n-parent','op','silent:image_generate:d','task','test','mine','c','d',1,'finished',2,'done','dropped');
            INSERT INTO service_ops VALUES('mine','command:c',x'00','attempt');
            INSERT INTO service_begin VALUES('attempt','mine','w',1);
            INSERT INTO service_end VALUES('attempt','mine','w',3);")?;
        tx.execute("INSERT INTO agent_image_rounds(call,binding) VALUES('c',?)",[serde_json::to_vec(&pin)?])?;
        frame_of(tx,"mine",2,json!({"event":"update","update":{"sessionUpdate":"tool_call_update","status":"completed","cowboyGeneratedImage":true,"content":[{"type":"content","content":{"type":"image","mimeType":"image/png","data":data}}]}}))?;
        Ok(())
    })?;
    let pending = calls::managed::summary(&d.root, "n-parent", "c")?;
    let read = deliver(&d, pending.clone(), None).await;
    assert_eq!(read["value"]["state"], "delivery_pending", "{read}");
    assert_eq!(
        deliver(&d, pending, Some("op")).await["error"]["code"],
        "unsupported_capability"
    );
    let batch = images::batch(&d.root, &d.binding, "c")?;
    assert_eq!(batch.items.len(), 1);
    let mut foreign = d.binding.clone();
    foreign.launch.session_id = "foreign".into();
    assert!(images::batch(&d.root, &foreign, "c").is_err());
    assert!(images::delivered(&d.root, &d.binding, &batch, vec!["/other/path".into()]).is_err());
    let path = format!("/managed/mine/artifacts/{}", batch.items[0].artifact.id);
    let v = images::delivered(&d.root, &d.binding, &batch, vec![path.clone()])?;
    assert_eq!(
        images::delivered(&d.root, &d.binding, &batch, vec![path.clone()])?,
        v
    );
    let result = calls::managed::summary(&d.root, "n-parent", "c")?;
    assert_eq!(result["result"]["artifacts"][0]["path"], path);
    assert!(!result.to_string().contains(&data));
    Ok(())
}
