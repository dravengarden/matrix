//! Session widgets. Each update adds a presentation position. The first and
//! the latest one carry the latest state, never a stale actionable copy. The
//! ones between are empty: the old Matrix kept one row for each widget.
mod artifacts;
pub(crate) use artifacts::{Files, Image, Wanted};
mod click;
mod rules;
use super::*;
pub(super) use click::{Click, current};
use rules as widgets;
use rules::interactions;
use rusqlite::{OptionalExtension, Transaction};
use serde_json::Map;
use sha2::{Digest, Sha256};

#[derive(Serialize, Deserialize)]
pub(crate) struct StoredWidget {
    widget_id: String,
    handle: String,
    revision: i64,
    state_version: i64,
    closed: bool,
    document: Value,
    created_at_ms: u64,
    updated_at_ms: u64,
    operation: String,
    decisions: Vec<Record>,
}
#[derive(Serialize, Deserialize)]
struct Record {
    active: bool,
    cmid: String,
    revision: i64,
    node_id: String,
    group_key: String,
    signature: String,
    labels: Vec<String>,
    message: String,
    created_at_ms: i64,
}
impl Record {
    fn view(&self) -> interactions::Decided<'_> {
        interactions::Decided {
            node_id: &self.node_id,
            group_key: &self.group_key,
            signature: &self.signature,
            labels: &self.labels,
            created_at_ms: self.created_at_ms,
        }
    }
}
fn success(value: Value) -> Value {
    json!({"schema":1,"state":"ok","value":value})
}
fn meta_view(widget: &StoredWidget) -> Value {
    json!({
        "widget_id": widget.widget_id,
        "handle": widget.handle,
        "title": widget.document["title"],
        "summary": widget.document.get("summary").cloned().unwrap_or(Value::Null),
        "revision": widget.revision,
        "state_version": widget.state_version,
        "closed": widget.closed,
        "updated_at_ms": widget.updated_at_ms,
    })
}

fn invalid(error: &widgets::Invalid) -> Value {
    json!({"schema":1,"state":"error","error":{"code":"invalid_widget","path":error.path,"message":error.message}})
}

fn outcome(code: &str, extra: Value) -> Value {
    let message = extra["message"].as_str().map_or_else(
        || "Read the current widgets and their revisions before updating an open widget.".into(),
        str::to_owned,
    );
    let mut value = json!({"schema":1,"state":"error","error":{"code":code,"message":message}});
    if let (Some(map), Value::Object(extra)) = (value.as_object_mut(), extra) {
        map.extend(extra);
    }
    value
}

/// An argument refusal that names the field and the rule, in fixed text
/// (the input is never echoed).
fn bad_argument(path: &str, message: &str) -> Value {
    outcome("invalid_argument", json!({"path":path,"message":message}))
}

const ID_RULE: &str = "expected an id of 1–64 characters [A-Za-z0-9_-]";

/// The first argument key outside `allowed`, as a refusal.
fn unknown_key(args: &Value, allowed: &[&str]) -> Option<Value> {
    let Value::Object(map) = args else {
        return Some(bad_argument("arguments", "expected an object"));
    };
    map.keys()
        .any(|key| !allowed.contains(&key.as_str()))
        .then(|| {
            bad_argument(
                "arguments",
                &format!("unknown key; accepted keys are {}", allowed.join(", ")),
            )
        })
}

fn generated_id(operation: &str) -> String {
    use sha2::{Digest as _, Sha256};
    format!(
        "w-{}",
        &format!("{:x}", Sha256::digest(operation.as_bytes()))[..16]
    )
}

fn cleared() -> Value {
    outcome(
        "cleared",
        json!({"message":"a Clear of this transcript interrupted the write and nothing was written; read the current widgets before retrying"}),
    )
}

fn changed_document(current: Option<&Value>, change: &Map<String, Value>) -> Result<Value, Value> {
    match change.get("type").and_then(Value::as_str) {
        Some("replace") => widgets::prepare_input(change.get("document").unwrap_or(&Value::Null))
            .map_err(|error| invalid(&error)),
        Some("patch") => {
            let current = current.ok_or_else(|| outcome("unknown_widget", json!({})))?;
            let ops = change
                .get("ops")
                .and_then(Value::as_array)
                .ok_or_else(|| bad_argument("change.ops", "expected an array of patch ops"))?;
            widgets::apply_patch(current, ops).map_err(|error| invalid(&error))
        }
        _ => Err(bad_argument(
            "change.type",
            "expected replace, patch or close",
        )),
    }
}

pub(crate) fn load(tx: &Transaction<'_>, s: &str, id: &str) -> Result<Option<StoredWidget>> {
    let bytes: Option<Vec<u8>> = tx
        .query_row(
            "SELECT body FROM session_widgets WHERE session=? AND id=? AND position>?",
            (s, id, clearing::position(tx, s)?),
            |r| r.get(0),
        )
        .optional()?;
    Ok(bytes.map(|v| serde_json::from_slice(&v)).transpose()?)
}
pub(crate) fn list(
    tx: &Transaction<'_>,
    s: &str,
    after: &str,
    closed: bool,
    limit: usize,
) -> Result<Value> {
    let mut stmt=tx.prepare("SELECT body FROM session_widgets WHERE session=? AND position>? AND id>? AND (? OR NOT json_extract(CAST(body AS TEXT),'$.closed')) ORDER BY id LIMIT ?")?;
    let mut rows = stmt.query((s, clearing::position(tx, s)?, after, closed, limit + 1))?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        items.push(meta_view(&serde_json::from_slice(
            row.get_ref(0)?.as_blob()?,
        )?));
    }
    let next = if items.len() > limit {
        items.pop();
        items[limit - 1]["widget_id"].clone()
    } else {
        Value::Null
    };
    Ok(json!({"widgets":items,"next":next}))
}
impl StoredWidget {
    pub(crate) fn read(&self) -> Value {
        let mut v = meta_view(self);
        v["document"] = json!(self.document.to_string());
        v["interactions"]=Value::Array(self.decisions.iter().take(20).map(|r|json!({"revision":r.revision,"node_id":r.node_id,"labels":r.labels,"message":r.message,"at_ms":r.created_at_ms})).collect());
        v
    }
    fn save(&self, tx: &Transaction<'_>, s: &str) -> Result<()> {
        let pos: u64 = tx.query_row(
            "SELECT coalesce(max(position),0)+1 FROM service_frames WHERE session=?",
            [s],
            |r| r.get(0),
        )?;
        tx.execute("INSERT INTO session_widgets VALUES(?,?,?,?) ON CONFLICT(session,id) DO UPDATE SET body=excluded.body",(s,&self.widget_id,pos,serde_json::to_vec(self)?))?;
        tx.execute(
            "INSERT INTO service_frames VALUES(?,?,?,?,?,'presentation')",
            (
                s,
                pos,
                format!("widget:{}", self.widget_id),
                self.state_version,
                self.updated_at_ms,
            ),
        )?;
        Ok(())
    }
}
pub(super) fn frame(
    tx: &Transaction<'_>,
    s: &str,
    id: &str,
    position: u64,
    version: i64,
) -> Result<String> {
    let first = tx
        .prepare_cached("SELECT 1 FROM session_widgets WHERE session=? AND id=? AND position=?")?
        .exists((s, id, position))?;
    let Some(w) = load(tx, s, id)?.filter(|w| first || w.state_version == version) else {
        return Ok(json!({"type":"runtime","frame":{"type":"worker_event","session_id":s,"event":{"event":"presentation"}}}).to_string());
    };
    let active = w
        .decisions
        .iter()
        .filter(|d| d.active)
        .map(Record::view)
        .collect::<Vec<_>>();
    let widget = json!({"widgetId":id,"handle":w.handle,"revision":w.revision,"stateVersion":w.state_version,"publishedAtMs":w.created_at_ms,"updatedAtMs":w.updated_at_ms,"origin":{"kind":"mcp","operation":w.operation},"closed":w.closed,"decided":interactions::decided_inputs(&w.document,&active),"document":w.document});
    let update = json!({"sessionUpdate":"notice","title":w.document["title"],"description":rules::description(&w.document),"severity":"info","_cowboy":{"widget":widget}});
    Ok(json!({"type":"runtime","frame":{"type":"worker_event","session_id":s,"event":{"event":"update","update":update}}}).to_string())
}
fn publish(
    tx: &Transaction<'_>,
    service: &Joined,
    files: &Files,
    s: &str,
    args: &Value,
    operation: &str,
    now: u64,
) -> Result<Value> {
    if let Some(refusal) = unknown_key(args, &["widget_id", "document"]) {
        return Ok(refusal);
    }
    let widget_id = match args.get("widget_id") {
        None => generated_id(operation),
        Some(Value::String(id)) if widgets::valid_id(id) => id.clone(),
        Some(_) => {
            return Ok(bad_argument(
                "widget_id",
                &format!("{ID_RULE}, or omit it to generate one"),
            ));
        }
    };
    let mut document = match widgets::prepare_input(&args["document"]) {
        Ok(document) => document,
        Err(error) => return Ok(invalid(&error)),
    };

    if let Some(w) = load(tx, s, &widget_id)? {
        return Ok(outcome("exists", json!({"widget":meta_view(&w)})));
    }
    let (count,open,used):(i64,i64,bool)=tx.query_row("SELECT count(*),count(*) FILTER(WHERE position>? AND NOT json_extract(CAST(body AS TEXT),'$.closed')),count(*) FILTER(WHERE id=?)>0 FROM session_widgets WHERE session=?",(clearing::position(tx,s)?,&widget_id,s),|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if used {
        return Ok(cleared());
    }
    if count >= 500 || open >= 200 {
        return Ok(outcome(
            "widget_limit",
            json!({"message":"at most 200 open and 500 total widgets per session"}),
        ));
    }
    if let Some(refusal) = artifacts::resolve(tx, service, s, &mut document, files)? {
        return Ok(refusal);
    }
    let handle = format!("w{}", count + 1);
    let w = StoredWidget {
        widget_id,
        handle,
        revision: 1,
        state_version: 1,
        document,
        created_at_ms: now,
        updated_at_ms: now,
        operation: operation.into(),
        closed: false,
        decisions: vec![],
    };
    w.save(tx, s)?;
    Ok(success(
        json!({"status":"committed","widget_id":w.widget_id,"handle":w.handle,"revision":1,"state_version":1}),
    ))
}
fn update(
    tx: &Transaction<'_>,
    service: &Joined,
    files: &Files,
    s: &str,
    args: &Value,
    operation: &str,
    now: u64,
) -> Result<Value> {
    if let Some(refusal) = unknown_key(args, &["widget_id", "expected_revision", "change"]) {
        return Ok(refusal);
    }
    let Some(widget_id) = args
        .get("widget_id")
        .and_then(Value::as_str)
        .filter(|id| widgets::valid_id(id))
    else {
        return Ok(bad_argument("widget_id", ID_RULE));
    };
    let Some(expected) = args.get("expected_revision").and_then(Value::as_i64) else {
        return Ok(bad_argument(
            "expected_revision",
            "expected the integer revision last read or committed",
        ));
    };
    let Some(change) = args.get("change").and_then(Value::as_object) else {
        return Ok(bad_argument(
            "change",
            "expected {type:\"replace\",document} | {type:\"patch\",ops} | {type:\"close\",summary?}",
        ));
    };
    let closing = change.get("type").and_then(Value::as_str) == Some("close");

    let Some(mut w) = load(tx, s, widget_id)? else {
        return Ok(outcome("unknown_widget", json!({})));
    };
    if expected != w.revision {
        return Ok(outcome("revision_conflict", json!({"current":w.revision})));
    }
    if w.closed {
        return Ok(outcome("closed", json!({})));
    }
    if closing {
        if let Some(summary) = change.get("summary") {
            if !summary.is_string() {
                return Ok(bad_argument("change.summary", "expected text"));
            }
            w.document["summary"] = summary.clone();
        }
        w.closed = true;
    } else {
        w.document = match changed_document(Some(&w.document), change) {
            Ok(doc) => doc,
            Err(v) => return Ok(v),
        };
    }
    if let Err(e) = rules::validate(&w.document) {
        return Ok(invalid(&e));
    }
    if let Some(refusal) = artifacts::resolve(tx, service, s, &mut w.document, files)? {
        return Ok(refusal);
    }
    for d in &mut w.decisions {
        d.active &= interactions::still_live(&w.document, &d.view())
    }
    w.revision += 1;
    w.state_version += 1;
    w.updated_at_ms = now;
    w.operation = operation.into();
    w.save(tx, s)?;
    Ok(success(
        json!({"status":"committed","widget_id":widget_id,"revision":w.revision,"state_version":w.state_version,"closed":w.closed}),
    ))
}
pub(crate) fn receipt(tx: &Transaction<'_>, s: &str, op: &str) -> Result<Option<(String, Value)>> {
    let prior: Option<(String, Vec<u8>)> = tx
        .query_row(
            "SELECT digest,response FROM widget_receipts WHERE session=? AND operation=?",
            (s, op),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    prior
        .map(|(d, b)| Ok((d, serde_json::from_slice(&b)?)))
        .transpose()
}
impl Joined {
    /// Fails with [`Wanted`] and without any change while `files` lacks a
    /// file that the document names.
    pub(crate) fn write_widget(
        &self,
        s: &str,
        op: &str,
        action: &str,
        args: &Value,
        files: &Files,
        allowed: impl Fn(&Transaction<'_>) -> Result<bool>,
    ) -> Result<Value> {
        ensure!(!self.db.needs_review(), "review");
        let result = self.db.write_with(|tx| {
            ensure!(allowed(tx)?, "denied");
            let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&(action, args))?));
            if let Some((prev, v)) = receipt(tx, s, op)? {
                return Ok(if prev == digest {
                    v
                } else {
                    outcome("operation_conflict", json!({}))
                });
            }
            shelved::open(tx, s)?;
            if clearing::waits(tx, s)? {
                return Ok(cleared());
            }
            ensure!(!(self.full)(), "full");
            let reply = match action {
                "widgets.publish" => publish(tx, self, files, s, args, op, (self.now)())?,
                "widgets.update" => update(tx, self, files, s, args, op, (self.now)())?,
                _ => bail!("unknown"),
            };
            tx.execute(
                "INSERT INTO widget_receipts VALUES(?,?,?,?)",
                (s, op, digest, serde_json::to_vec(&reply)?),
            )?;
            Ok(reply)
        })?;
        self.changed(s);
        Ok(result)
    }
}
