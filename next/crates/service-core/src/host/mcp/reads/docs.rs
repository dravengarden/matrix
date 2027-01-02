use super::*;
use crate::{
    generated::{FilePart, LogPage, PinMeta},
    host::{mcp::Machines, mcp::Refusal},
    join::{
        manage::Place,
        present::{MESSAGE, change_of},
    },
};
use machine_wire::CheckoutView;
use std::{sync::Arc, time::Duration};

pub const SDK: &str = r#"export interface Cowboy{docs:{
list():Promise<{docs:PinnedDoc[];active_spec_id:string|null;specs:unknown}>;
read(doc_id:string,q?:TextWindow):Promise<{doc:PinnedDoc;state:"live"|"unavailable"|"removed"|"detached";text:string;range:TextRange;disk_changed:boolean|null;snapshot_truncated:boolean;provenance:{machine_id:string|null;branch:string|null;head_sha:string|null}|null;spec:null}>}}
type PinnedDoc={id:string;session_id:string;title:string;source_kind:"workspace_file"|"vasco_spec"|"session_message";workspace_path:string|null;change_id:string|null;message_id:string|null;presented_by:"agent"|"human";revision_label:string|null;snapshot_sha:string;previous_snapshot_sha:string|null;request_feedback:boolean};
"#;
pub const FAMILY: Family = Family {
    operations: &["docs.list", "docs.read"],
    receipts: None,
    open: |d| d.policy.mode != Mode::List && d.sources.pins,
    answer: |door, ask| Box::pin(documents(door, ask)),
};
const NO_SPECS: &str = "This Matrix does not evaluate specifications. Their states and digests come from vasco in the checkout.";
const MISSING: &str = "not_found: Pinned doc, Session or source not found";

fn metadata(r: &Reader, p: &PinMeta) -> anyhow::Result<Value> {
    let a = p.presentation.as_ref();
    let message = a.and_then(|v| v.path.strip_prefix(MESSAGE));
    let path = a.filter(|_| message.is_none()).map(|v| &*v.path);
    let change = path.and_then(change_of);
    let updated: Option<u64> = if a.is_some() {
        r.tx.query_row(
            "SELECT changed FROM service_frames WHERE session=? AND position=?",
            (&p.session, p.first),
            |row| row.get(0),
        )
        .optional()?
    } else {
        None
    };
    Ok(
        json!({"id":p.id,"owner_user_id":r.owner,"session_id":p.session,"title":p.title,"status":"active",
 "presented_by":if a.is_some(){"agent"}else{"human"},
 "source_kind":if change.is_some(){"vasco_spec"}else if path.is_some(){"workspace_file"}else{"session_message"},
 "summary":a.and_then(|v|v.summary.as_ref()),"workspace_path":path,"change_id":change,"message_id":message,
 "revision_label":a.map(|v|&v.revision),"request_feedback":a.is_some_and(|v|v.feedback),
 "snapshot_sha":p.digest,"previous_snapshot_sha":crate::join::Joined::earlier_pin(r.tx,p)?,
 "created_at_ms":p.created,"updated_at_ms":updated.unwrap_or(p.created)}),
    )
}

fn read(r: &Reader, op: &str, args: &Value) -> Read {
    let session = &r.door.binding.launch.session_id;
    let id = if op == "docs.list" {
        only_keys(args, &[])?;
        None
    } else {
        only_keys(args, &["doc_id", "offset", "chars"])?;
        Some(arg_str(args, "doc_id")?)
    };
    let mut stmt=r.tx.prepare("SELECT id,metadata FROM message_pins WHERE session=?1 AND (?2 IS NULL OR id=?2) AND json_extract(metadata,'$.unpinned') IS NOT TRUE ORDER BY rowid DESC").map_err(|_|"unavailable")?;
    let rows = stmt
        .query_map((session, id), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|_| "unavailable")?;
    let mut docs = vec![];
    // The specification that the agent presented last is the active one.
    let mut active: Option<(u64, Value)> = None;
    for row in rows {
        let (key, raw) = row.map_err(|_| "unavailable")?;
        let pin: PinMeta = serde_json::from_str(&raw).map_err(|_| "unavailable")?;
        if pin.id != key || pin.session != *session {
            return Err(MISSING.into());
        }
        let doc = metadata(r, &pin).map_err(|_| "unavailable")?;
        if id.is_some() {
            let text = crate::join::Joined::observed_pin(r.tx, &pin).map_err(|_| MISSING)?;
            let file = !doc["workspace_path"].is_null();
            let place = r
                .door
                .root
                .document_place(r.tx, session)
                .map_err(|_| "unavailable")?
                .filter(|_| file);
            return Ok(
                json!({"doc":doc,"state":if file {"unavailable"} else {"live"},"text":text,"snapshot_truncated":false,
                "disk_changed":if file {Value::Null} else {json!(false)},"provenance":null,"spec":null,"closed_in":null,"living_spec_targets":[],
                "place":place.map(|p|[p.machine,p.root])}),
            );
        }
        if doc["source_kind"] == "vasco_spec"
            && active.as_ref().is_none_or(|(at, _)| *at < pin.first)
        {
            active = Some((pin.first, doc["change_id"].clone()));
        }
        docs.push(doc);
    }
    if id.is_some() {
        return Err(MISSING.into());
    }
    Ok(
        json!({"docs":docs,"active_spec_id":active.map(|(_,id)|id),"specs":{"available":false,"diagnostic":NO_SPECS}}),
    )
}

/// The ledger answers first. Only then, without its lock, the Machine says
/// what the file is now. Without an answer the snapshot stands.
async fn documents(door: Door, ask: Ask) -> Value {
    // The worker waits 8 seconds for the whole answer.
    const FILE: Duration = Duration::from_secs(5);
    const LOG: Duration = Duration::from_millis(1500);
    let args = ask.arguments.clone();
    let (peers, session) = (door.peers.upgrade(), door.binding.launch.session_id.clone());
    let mut all = answer(door, ask, read);
    let Some(value) = all.get_mut("value").filter(|v| v["text"].is_string()) else {
        return all;
    };
    let place = value.as_object_mut().and_then(|v| v.remove("place"));
    let place = place.and_then(|p| serde_json::from_value::<[String; 2]>(p).ok());
    let path = value["doc"]["workspace_path"].as_str().map(str::to_owned);
    if let (Some(peers), Some([machine, root]), Some(path)) = (peers, place, path) {
        let place = Place { machine, root };
        let file = file(&peers, &place, &session, &path);
        match clock::timeout(FILE, file).await {
            Ok(Ok(Some(text))) => {
                value["state"] = json!("live");
                value["disk_changed"] = json!(value["text"] != text.as_str());
                value["text"] = json!(text);
            }
            Ok(Ok(None)) => value["state"] = json!("removed"),
            _ => {}
        }
        value["provenance"] = json!({"machine_id":place.machine,"branch":null,"head_sha":null});
        if value["state"] == "live" {
            let view = CheckoutView::Log {
                root: place.root,
                after: None,
                worktrees: Vec::new(),
            };
            let log = peers.view(place.machine, session, view);
            if let Ok(Ok(raw)) = clock::timeout(LOG, log).await
                && let Ok(page) = serde_json::from_value::<LogPage>(raw)
            {
                value["provenance"]["branch"] = json!(page.branch);
                value["provenance"]["head_sha"] = json!(page.head);
            }
        }
    }
    match super::documents::text_window(value, "text", &args) {
        Ok(()) => all,
        Err(message) => {
            answer::refused(message.split(':').next().unwrap_or("unavailable"), &message)
        }
    }
}

/// The whole text of a file in the checkout, or none when it is not there.
pub async fn file(
    peers: &Arc<Machines>,
    place: &Place,
    session: &str,
    path: &str,
) -> anyhow::Result<Option<String>> {
    let mut text = String::new();
    let mut revision = None;
    for _ in 0..32 {
        let view = CheckoutView::File {
            path: path.into(),
            root: place.root.clone(),
            offset: text.len() as u64,
            revision: revision.clone(),
        };
        let asked = peers
            .clone()
            .view(place.machine.clone(), session.into(), view);
        let raw = match asked.await {
            Ok(raw) => raw,
            Err(Refusal::Said((404, "no such file here"))) => return Ok(None),
            Err(_) => anyhow::bail!("file unavailable"),
        };
        let part: FilePart = serde_json::from_value(raw)?;
        anyhow::ensure!(
            part.binary != Some(true)
                && part.limited != Some(true)
                && part.media.is_none()
                && !part.text.is_empty()
                && !part.text.contains('\0')
                && part.size <= 1048576
                && revision.as_ref().is_none_or(|r| r == &part.revision),
            "incomplete file"
        );
        revision = Some(part.revision);
        text.push_str(&part.text);
        let offset = text.len() as u64;
        if part.next.is_none() {
            anyhow::ensure!(offset == part.size, "file changed");
            return Ok(Some(text));
        }
        anyhow::ensure!(
            part.next == Some(offset) && offset < part.size,
            "wrong offset"
        );
    }
    anyhow::bail!("too many parts")
}
