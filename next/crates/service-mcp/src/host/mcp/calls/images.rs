//! Local, pinned image rounds only. Preparation cannot start a worker.
use super::*;
use calls::images::{self, Pin, Preparation, Receipt, Target};
use input::relative_file;
use machine_wire::execution as ex;

pub(super) const HELP: &str = r#"
Native images: calls.start {capability:"image.generate"|"image.edit",instruction,provider?:"codex",files?,child_session_id?,title?,notify?}. files are up to 4 png, jpg or webp paths relative to this checkout. image.edit needs files or the child_session_id of an earlier image call, which continues its conversation. Codex draws on its own signed-in account and its image quota. Only matrix_execute calls.result {call_id} delivers the verified PNG files (at most 4) with their path on this Machine and their artifact URL; a widget image can show one with {kind:"artifact",url}. Check the same operation after an uncertain reply.
"#;

const MAX_FILES: usize = 4;
/// The caller waits eight seconds for an answer, and the Machine needs some.
const REST: Duration = Duration::from_secs(4);

/// Who would draw for this session, or why nobody does.
fn target(d: &Door) -> Result<Target, &'static str> {
    let l = &d.binding.launch;
    let own = match (l.provider.as_str(), l.execution_binding.as_deref()) {
        ("codex", None) => true,
        ("antigravity", Some(ex::LaunchBinding::Colocated(_))) => false,
        _ => return Err("unsupported_capability"),
    };
    if l.system || d.sources.image_generations.is_empty() {
        return Err("unsupported_capability");
    }
    if own && !d.sources.image_own_account {
        return Err("same_agent");
    }
    d.peers
        .upgrade()
        .and_then(|m| m.extension_inventory(&d.machine))
        .ok_or("unsupported_capability")
        .and_then(|(_, rows)| d.image_target(&rows))
}
pub(super) fn available(d: &Door) -> bool {
    target(d).is_ok()
}
fn unavailable(reason: &str) -> Value {
    let message = match reason {
        "same_agent" => {
            "A Codex session may not draw on its own account until the operator allows it."
        }
        "image_account_signed_out" => {
            "The Codex account that draws for this project is signed out, or its sign-in is not ready on this Machine. No other account is used."
        }
        "image_account_ambiguous" => {
            "Several Codex accounts have this project on this Machine, so none is chosen to draw."
        }
        _ => return no(reason),
    };
    refused(reason, message)
}
/// Whether the operation was accepted before is not known here.
fn unknown(code: &str) -> Value {
    json!({"schema":1,"state":"error","error":{"code":code,"admission":"unknown"}})
}
fn purpose(args: &Value) -> Option<&'static str> {
    match (args["capability"].as_str(), args["purpose"].as_str()) {
        (Some("image.generate"), _) | (_, Some("image_generate")) => Some("image_generate"),
        (Some("image.edit"), _) | (_, Some("image_edit")) => Some("image_edit"),
        _ => None,
    }
}
pub(super) fn requested(args: &Value) -> bool {
    purpose(args).is_some()
}
/// The entry of the pictures in calls.capabilities.
pub(super) fn entry(d: &Door) -> Value {
    json!({"id":"image","tasks":["image.generate","image.edit"],"enabled":target(d).is_ok(),
        "providers":target(d).map_or(vec![],|_|vec!["codex"])})
}
pub(super) fn capability(d: &Door, args: &Value) -> Value {
    if args.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !matches!(k.as_str(), "capability" | "if_revision"))
    }) {
        return no("invalid_argument");
    }
    let target = match target(d) {
        Ok(target) => target,
        Err(reason) => return unavailable(reason),
    };
    let rev = target.generation;
    if args["if_revision"] == *rev {
        return ok(json!({"revision":rev,"unchanged":true}));
    }
    ok(
        json!({"revision":rev,"capability":args["capability"],"available":true,"providers":["codex"],
        "limits":{"input_files":MAX_FILES,"input_types":["png","jpg","jpeg","webp"],"output_images":4,
            "output_type":"png","image_bytes":8_388_608,"image_pixels":16_777_216}}),
    )
}
/// The call as the ledger knows it, and the files of the caller's checkout.
fn parse(mut args: Value, op: &str) -> Result<(calls::managed::Start, Vec<String>), Value> {
    let invalid = || no("invalid_argument");
    let purpose = purpose(&args).ok_or_else(invalid)?;
    let fields = args.as_object_mut().ok_or_else(invalid)?;
    if fields.keys().any(|k| {
        !matches!(
            k.as_str(),
            "provider"
                | "instruction"
                | "title"
                | "notify"
                | "purpose"
                | "capability"
                | "files"
                | "child_session_id"
        )
    }) || (fields.contains_key("purpose") && fields.contains_key("capability"))
        || fields
            .get("provider")
            .is_some_and(|v| v != "codex" && v != "auto")
    {
        return Err(invalid());
    }
    fields.remove("capability");
    let files: Vec<String> = fields
        .remove("files")
        .map_or(Ok(vec![]), serde_json::from_value)
        .map_err(|_| invalid())?;
    fields.insert("purpose".into(), json!("analysis"));
    fields.insert("provider".into(), json!("codex"));
    let mut start = input::parse("calls.start", args, op).map_err(|e| e.value())?;
    let distinct = files
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    if files.len() > MAX_FILES
        || distinct != files.len()
        || files.iter().any(|f| !relative_file(f))
        || (purpose == "image_edit" && files.is_empty() && start.child.is_none())
    {
        return Err(refused(
            "invalid_argument",
            "Image calls take up to 4 different files with paths relative to this checkout, and image.edit needs files or child_session_id.",
        ));
    }
    start.purpose = purpose.into();
    start.instruction = images::prompt(purpose, &files, &start.instruction);
    Ok((start, files))
}
/// What the Machine says about an input file, in words the agent can use.
fn unprepared(code: &str) -> Value {
    let message = match code {
        "context_unreadable" => "An input image does not exist or cannot be read.",
        "context_unsupported" => {
            "An input image must be a png, jpg, jpeg or webp file of at most 8 MiB in this checkout, and no link."
        }
        "input_changed" => "An input image changed while it was copied. Try again.",
        _ => return no("image_preparation_failed"),
    };
    refused(code, message)
}
/// A round replaces the folder of the last one, so its pictures come first.
async fn collect(d: &Door, child: &str, op: &str) -> Result<(), Value> {
    let parent = &d.binding.launch.session_id;
    let Ok(Some(last)) = images::last_call(&d.root, parent, child) else {
        return Err(no("image_child_unavailable"));
    };
    let Ok(value) = calls::managed::summary(&d.root, parent, &last) else {
        return Err(no("image_child_unavailable"));
    };
    if value["state"] == "delivery_pending" {
        let answer = deliver(d, value, Some(op)).await;
        // A round that drew nothing has nothing to lose.
        if answer["state"] == "error" && answer["error"]["code"] != "image_unavailable" {
            return Err(refused(
                "image_delivery_pending",
                "Read the last result of this child first.",
            ));
        }
    }
    Ok(())
}
async fn prepare(d: &Door, target: &Target, ask: images::Ask<'_>) -> Result<ex::ImageRound, Value> {
    let until = tokio::time::Instant::now() + REST;
    loop {
        match images::prepare(&d.root, &d.binding, &d.machine, target, &ask) {
            Ok(Preparation::Round(round)) => return Ok(round),
            Ok(Preparation::Closed) => {
                return Err(refused(
                    "image_child_unavailable",
                    "This child cannot continue. Start a new image call and name the picture in files.",
                ));
            }
            Ok(Preparation::Resting) if tokio::time::Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            Ok(Preparation::Resting) => {
                return Err(refused(
                    "image_child_busy",
                    "The child is still ending its last round. Repeat this call with the same operation.",
                ));
            }
            Err(_) => return Err(no("image_unavailable")),
        }
    }
}
pub(super) async fn start(d: &Door, args: Value, op: String) -> Value {
    let (mut start, files) = match parse(args.clone(), &op) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let parent = &d.binding.launch.session_id;
    // On this Machine preparation replaces a child's snapshot. Serialize
    // receipt lookup through admission so duplicate starts cannot replace it.
    let Ok(_guard) = d.sources.image_preparation.try_lock() else {
        return unknown("image_preparation_busy");
    };
    let hash = images::operation(&args, &start.purpose, start.notify);
    match images::replay(&d.root, parent, &op, &hash) {
        Ok(Receipt::New) => {}
        Ok(Receipt::Accepted(v)) => return ok(v),
        Ok(Receipt::Conflict) => return no("operation_conflict"),
        Err(_) => return unknown("unavailable"),
    }
    // Only after the receipt: an accepted round stays accepted when the
    // account has signed out since, or the agent would draw a second time.
    let target = match target(d) {
        Ok(target) => target,
        Err(reason) => return unavailable(reason),
    };
    if let Some(child) = &start.child
        && let Err(refusal) = collect(d, child, &op).await
    {
        return refusal;
    }
    let ask = images::Ask {
        operation: &op,
        child: start.child.as_deref(),
        files: &files,
    };
    let round = match prepare(d, &target, ask).await {
        Ok(round) => round,
        Err(refusal) => return refusal,
    };
    let Some(m) = d.peers.upgrade() else {
        return no("machine_unavailable");
    };
    let action = ex::Action::PrepareManagedRound {
        round: Box::new(round.clone()),
    };
    let prepared = match m.image_round(&d.machine, &d.binding, action).await {
        Ok(ex::Response::ManagedRound { prepared }) => prepared,
        Ok(ex::Response::ManagedRoundRefused { code }) => return unprepared(&code),
        _ => return no("image_preparation_failed"),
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
        || self::target(d).as_ref() != Ok(&target)
        || !m.calls_open(&d.machine, &d.binding)
    {
        return no("image_preparation_failed");
    }
    start.image = Some(Pin {
        binding: b,
        generation: target.generation,
        account: target.account,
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
    let (q, files) = parse(args.clone(), "op").unwrap();
    assert_eq!(q.purpose, "image_generate");
    assert_eq!(q.provider, "codex");
    assert!(q.notify && files.is_empty());
    assert!(
        q.instruction
            .starts_with("Use native image generation to generate")
    );
    assert!(q.instruction.ends_with("workspace: [].\npaint"));
    for k in ["root", "sessions", "risk", "preset", "purpose", "provider"] {
        args[k] = json!("other");
        assert!(parse(args.clone(), "op").is_err());
        args.as_object_mut().unwrap().remove(k);
    }
}
#[test]
fn an_edit_names_its_files_or_the_child_that_drew() {
    let ask = |extra: Value| {
        let mut args = json!({"capability":"image.edit","instruction":"blue"});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        parse(args, "op")
    };
    let (q, files) = ask(json!({"files":["art/a.png","b.webp"]})).unwrap();
    assert_eq!(files, ["art/a.png", "b.webp"]);
    assert_eq!(q.purpose, "image_edit");
    assert!(q.instruction.contains(r#"edit the requested image"#));
    assert!(q.instruction.contains(r#"["art/a.png","b.webp"]"#));
    let (q, _) = ask(json!({"child_session_id":"n-c-1"})).unwrap();
    assert_eq!(q.child.as_deref(), Some("n-c-1"));
    for bad in [
        json!({}),
        json!({"files":[]}),
        json!({"files":"a.png"}),
        json!({"files":["a.png","a.png"]}),
        json!({"files":["../a.png"]}),
        json!({"files":["/a.png"]}),
        json!({"files":["1.png","2.png","3.png","4.png","5.png"]}),
        json!({"child_session_id":"no/id"}),
    ] {
        assert!(ask(bad.clone()).is_err(), "{bad}");
    }
}
pub(super) async fn deliver(d: &Door, mut value: Value, operation: Option<&str>) -> Value {
    // Read programs carry no operation. A resumed read must not deliver files.
    if operation.is_none() {
        return ok(value);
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
    // A finished round is paid for. Its pictures arrive even when the account
    // has since signed out, but not after the operator switched images off.
    if !d.sources.image_generations.contains(&batch.pin.generation) {
        return no("unsupported_capability");
    }
    let Some(peers) = d.peers.upgrade() else {
        return no("machine_unavailable");
    };
    if d.machine != batch.pin.binding.machine_id {
        return no("machine_unavailable");
    }
    let mut paths = vec![];
    for item in &batch.items {
        let action = ex::Action::DeliverManagedArtifact {
            delivery: Box::new(item.clone()),
        };
        let Ok(ex::Response::ManagedArtifact { path }) =
            peers.image_round(&d.machine, &d.binding, action).await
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
    _dir.1.write_with(|tx|{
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
