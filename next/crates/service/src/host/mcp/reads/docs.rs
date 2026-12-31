use super::*;
use crate::generated::PinMeta;
pub(in crate::host::mcp) const SDK: &str = r#"export interface Cowboy{docs: {list():Promise<unknown>;read(id:string,q?:TextWindow):Promise<unknown>}}
"#;
pub(in crate::host::mcp) const FAMILY: Family = Family {
    operations: &["docs.list", "docs.read"],
    receipts: None,
    open: |d| d.policy.mode != Mode::List && d.sources.pins,
    answer: |door, ask| Box::pin(async move { answer(door, ask, read) }),
};
const MISSING: &str = "not_found: Pinned doc, Session or source not found";
fn metadata(p: &PinMeta, owner: &str) -> Value {
    let a = p.presentation.as_ref();
    json!({"id":p.id,"owner_user_id":owner,"session_id":p.session,"title":p.title,"status":"active",
 "presented_by":if a.is_some(){"agent"}else{"human"},
 "source_kind":if a.is_some(){"workspace_file"}else{"session_message"},
 "summary":a.and_then(|v|v.summary.as_ref()),"workspace_path":a.map(|v|&v.path),
 "revision_label":a.map(|v|&v.revision),"request_feedback":a.is_some_and(|v|v.feedback),
 "snapshot_sha":p.digest,"created_at_ms":p.created,"updated_at_ms":p.created})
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
    for row in rows {
        let (key, raw) = row.map_err(|_| "unavailable")?;
        let pin: PinMeta = serde_json::from_str(&raw).map_err(|_| "unavailable")?;
        if pin.id != key || pin.session != *session {
            return Err(MISSING.into());
        }
        let doc = metadata(&pin, r.owner);
        if id.is_some() {
            let text = crate::join::Joined::observed_pin(r.tx, &pin).map_err(|_| MISSING)?;
            let mut v = json!({"doc":doc,"state":"detached","text":text,"snapshot_truncated":false,"disk_changed":null,"provenance":null,"spec":null,"closed_in":null,"living_spec_targets":[]});
            super::documents::text_window(&mut v, "text", args)?;
            return Ok(v);
        }
        docs.push(doc);
    }
    if id.is_some() {
        return Err(MISSING.into());
    }
    Ok(json!({"docs":docs,"active_spec_id":null,"specs":{"available":false}}))
}
