use super::*;
family!(
    "documents",
    ["documents.list", "documents.read"],
    |d: &Door| d.sources.drafts,
    r#"export type DocumentMeta={id:string;kind:"document"|"folder";title:string;parent_id:string|null;revision:number;body_revision:number;metadata_revision:number;updated_at_ms:number;deleted:boolean};
export type Document=DocumentMeta&{body:string;attachments:number;range:TextRange};
export interface Cowboy{documents: {//owner's Drafts;id order;last id resumes,default50/max200
list(q?:{after?:string;limit?:number;include_deleted?:boolean}):Promise<DocumentMeta[]>;
read(id:string,q?:TextWindow&{include_deleted?:boolean}):Promise<Document>}}
// body_revision changed: restart paging; use limit:50.
"#
);
fn read(r: &Reader, op: &str, args: &Value) -> Read {
    library(r.tx, r.owner, op, args)
}
fn library(tx: &Transaction<'_>, owner: &str, op: &str, args: &Value) -> Read {
    if op == "documents.list" {
        only_keys(args, &["after", "limit", "include_deleted"])?;
        let after = after_id(args)?;
        let deleted = optional_bool(args, "include_deleted")?;
        let limit = page_limit(args, 50, 200)?;
        // One lookahead row distinguishes a complete legacy read from a page.
        // The default is 50, so lookahead stays inside the store's 200-row bound.
        let fetch = limit + usize::from(!explicit_arg(args, "limit"));

        let mut stmt=tx.prepare("SELECT metadata FROM library_documents WHERE owner=? AND id>? AND (? OR json_extract(CAST(metadata AS TEXT),'$.deleted') IS NOT TRUE) ORDER BY id LIMIT ?").map_err(|_|"unavailable")?;
        let rows = stmt
            .query_map((owner, after.unwrap_or(""), deleted, fetch), |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .map_err(|_| "unavailable")?;
        let mut docs = vec![];
        for raw in rows {
            let doc: Value = serde_json::from_slice(&raw.map_err(|_| "unavailable")?)
                .map_err(|_| "unavailable")?;
            docs.push(document_view(&doc, false));
        }
        require_page(args, docs.len(), limit)?;
        return Ok(Value::Array(docs));
    }
    only_keys(args, &["id", "offset", "chars", "include_deleted"])?;
    let id = arg_str(args, "id")?;
    let deleted = optional_bool(args, "include_deleted")?;
    let bytes: Vec<u8> = tx
        .query_row(
            "SELECT document FROM library_documents WHERE owner=? AND id=?",
            (owner, id),
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| "unavailable")?
        .ok_or("not_found")?;
    let doc: Value = serde_json::from_slice(&bytes).map_err(|_| "unavailable")?;
    if !deleted && doc["deleted"] == true {
        return Err("not_found".into());
    }
    let mut value = document_view(&doc, true);
    text_window(&mut value, "body", args)?;
    Ok(value)
}
pub(in crate::host::mcp) fn document_view(document: &Value, body: bool) -> Value {
    let mut view = document.clone();
    if let Some(object) = view.as_object_mut() {
        let attachments = object
            .remove("attachments")
            .and_then(|value| value.as_array().map(Vec::len))
            .unwrap_or(0);
        if body {
            object.insert("attachments".into(), json!(attachments));
        } else {
            object.remove("body");
        }
    }
    view
}
fn require_page(args: &Value, count: usize, limit: usize) -> Result<(), String> {
    if count > limit && !explicit_arg(args, "limit") {
        return Err("page_required".into());
    }
    Ok(())
}
pub(in crate::host::mcp) fn text_window(
    value: &mut Value,
    field: &str,
    args: &Value,
) -> Result<(), String> {
    let offset = usize::try_from(arg_u64(args, "offset", 0, u64::from(u32::MAX))?)
        .map_err(|_| "invalid_argument")?;
    let count = usize::try_from(arg_chars(args, 1000, 4000)?).map_err(|_| "invalid_argument")?;
    if let Some(text) = value[field].as_str() {
        let total = text.chars().count();
        // Older callers may append to an unwindowed document or treat a call
        // result as complete. Never silently turn that full read into a prefix.
        if !explicit_arg(args, "offset") && !explicit_arg(args, "chars") && total > count {
            return Err("text_window_required".into());
        }
        let offset = offset.min(total);
        let body: String = text.chars().skip(offset).take(count).collect();
        let end = offset + body.chars().count();
        value[field] = json!(body);
        value["range"] = json!({"offset":offset,"next":(end<total).then_some(end),"total":total});
    }
    Ok(())
}

#[test]
fn owner_library_pages_and_windows() {
    let mut db = rusqlite::Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    tx.execute_batch(
        "CREATE TABLE library_documents(owner TEXT,id TEXT,metadata BLOB,document BLOB)",
    )
    .unwrap();
    for (owner, id, deleted) in [("a", "a", true), ("a", "c", false), ("b", "b", false)] {
        let data=serde_json::to_vec(&json!({"id":id,"body":"字".repeat(1001),"attachments":[{"name":"private"}],"deleted":deleted})).unwrap();
        tx.execute(
            "INSERT INTO library_documents VALUES(?,?,?,?)",
            (owner, id, &data, &data),
        )
        .unwrap();
    }
    let list = |a: Value| library(&tx, "a", "documents.list", &a);
    assert_eq!(
        list(json!({})).unwrap(),
        json!([{"id":"c","deleted":false}])
    );
    assert_eq!(
        list(json!({"include_deleted":true,"limit":1})).unwrap()[0]["id"],
        "a"
    );
    assert_eq!(list(json!({"after":"a"})).unwrap()[0]["id"], "c");
    let read = |a: Value| library(&tx, "a", "documents.read", &a);
    for id in ["a", "b"] {
        assert_eq!(read(json!({"id":id})).unwrap_err(), "not_found");
    }
    assert_eq!(read(json!({"id":"c"})).unwrap_err(), "text_window_required");
    let d = read(json!({"id":"a","include_deleted":true,"offset":1000})).unwrap();
    assert_eq!(d["body"], "字");
    assert_eq!(d["attachments"], 1);
}
