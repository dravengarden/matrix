//! The existing Drafts HTTP protocol. The account named by the signed-in
//! cookie owns every row. The page must also still belong to that account.
mod rules;
mod session;
use super::*;
use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode as Code, header},
    response::{IntoResponse, Response as Reply},
    routing::{get, post},
};
use rules::*;
use rusqlite::{OptionalExtension, Transaction};
pub(super) use session::RECOVERY as UNCONFIRMED;
use sha2::{Digest, Sha256};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS library_documents(
        owner TEXT NOT NULL,id TEXT NOT NULL,metadata BLOB NOT NULL,document BLOB NOT NULL,
        PRIMARY KEY(owner,id)) STRICT;
        CREATE TABLE IF NOT EXISTS library_operations(
        owner TEXT NOT NULL,operation TEXT NOT NULL,digest BLOB NOT NULL,
        PRIMARY KEY(owner,operation)) STRICT;
        CREATE TABLE IF NOT EXISTS library_history(
        owner TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,updated INTEGER NOT NULL,
        summary BLOB NOT NULL,document BLOB NOT NULL,PRIMARY KEY(owner,id,revision)) STRICT;
        CREATE TABLE IF NOT EXISTS library_purged(
        owner TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,
        PRIMARY KEY(owner,id)) STRICT;",
    )?;
    Ok(())
}

fn entries(tx: &Transaction<'_>, owner: &str) -> Result<Vec<DraftDocument>> {
    let mut stmt =
        tx.prepare("SELECT metadata FROM library_documents WHERE owner=? ORDER BY rowid")?;
    let mut rows = stmt.query([owner])?;
    let mut docs = vec![];
    while let Some(row) = rows.next()? {
        docs.push(serde_json::from_slice(row.get_ref(0)?.as_blob()?)?);
    }
    Ok(docs)
}

pub(super) fn document(
    tx: &Transaction<'_>,
    owner: &str,
    id: &str,
) -> Result<Option<DraftDocument>> {
    let bytes = tx
        .query_row(
            "SELECT document FROM library_documents WHERE owner=? AND id=?",
            (owner, id),
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?;
    Ok(bytes.map(|b| serde_json::from_slice(&b)).transpose()?)
}

/// When a shared folder is removed its direct contents move to its parent.
/// Both copies advance together so stale move operations still conflict.
pub(super) fn unfile(tx: &Transaction<'_>, folder: &str, parent: Option<&Id>) -> Result<()> {
    let mut stmt=tx.prepare("SELECT owner,id FROM library_documents WHERE json_extract(CAST(metadata AS TEXT),'$.parent_id')=?")?;
    let ids = stmt
        .query_map([folder], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (owner, id) in ids {
        let mut doc = document(tx, &owner, &id)?.context("missing draft")?;
        doc.parent_id = parent.cloned();
        doc.metadata_revision += 1;
        doc.revision += 1;
        save(tx, &owner, &doc)?;
    }
    Ok(())
}

pub(super) fn save(tx: &Transaction<'_>, owner: &str, doc: &DraftDocument) -> Result<()> {
    let mut meta = serde_json::to_value(doc)?;
    let fields = meta.as_object_mut().context("invalid document")?;
    fields.remove("body");
    fields.remove("attachments");
    tx.execute("INSERT INTO library_documents VALUES(?,?,?,?) ON CONFLICT(owner,id) DO UPDATE SET metadata=excluded.metadata,document=excluded.document",
        (owner,&doc.id,serde_json::to_vec(&meta)?,serde_json::to_vec(doc)?))?;
    Ok(())
}

fn snapshot(tx: &Transaction<'_>, owner: &str, d: &DraftDocument, now: i64) -> Result<()> {
    let newest = tx.query_row(
        "SELECT max(updated) FROM library_history WHERE owner=? AND id=?",
        (owner, &d.id),
        |r| r.get(0),
    )?;
    if keeps_snapshot(now, d.updated_at_ms, newest) {
        tx.execute(
            "INSERT INTO library_history VALUES(?,?,?,?,?,?)",
            (
                owner,
                &d.id,
                d.revision,
                d.updated_at_ms,
                serde_json::to_vec(&DraftSnapshotSummary::from(d))?,
                serde_json::to_vec(d)?,
            ),
        )?;
        tx.execute("DELETE FROM library_history WHERE owner=?1 AND id=?2 AND revision IN
          (SELECT revision FROM library_history WHERE owner=?1 AND id=?2 ORDER BY revision DESC LIMIT -1 OFFSET ?3)",
          (owner,&d.id,HISTORY_LIMIT))?;
    }
    Ok(())
}

pub(super) fn mutate(
    tx: &Transaction<'_>,
    owner: &str,
    m: DraftMutation,
    now: i64,
    full: bool,
) -> Result<(Code, Value)> {
    let id = &m.document_id;
    let key = (owner, id);
    if let Some(revision) = tx
        .query_row(
            "SELECT revision FROM library_purged WHERE owner=? AND id=?",
            key,
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    {
        return Ok((
            Code::GONE,
            json!({"error":"This draft was permanently deleted","id":id,"purged":true,"revision":revision}),
        ));
    }
    let digest = Sha256::digest(serde_json::to_vec(&m)?);
    let old = document(tx, owner, id)?;
    if let Some(bytes) = tx
        .query_row(
            "SELECT digest FROM library_operations WHERE owner=? AND operation=?",
            (owner, &m.operation_id),
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?
    {
        if bytes[..] != digest[..] {
            return Ok(invalid("Operation already used"));
        }
        return Ok((Code::OK, json!(old.context("missing draft")?)));
    }
    let mut docs = entries(tx, owner)?;
    if let Some(current) = &old {
        *docs
            .iter_mut()
            .find(|d| &d.id == id)
            .context("missing metadata")? = current.clone();
    }
    let folders = tx
        .prepare("SELECT id,name,parent,project,t.since FROM service_folders f LEFT JOIN service_folder_trash t ON t.folder=f.id")?
        .query_map([], |r| {
            Ok(Folder {
                trashed_ms:r.get(4)?, trash_batch: None, defaults: None,
                id: r.get(0)?,
                name: r.get(1)?,
                parent: r.get(2)?,
                project: r.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if folders.iter().any(|f| &f.id == id) {
        return Ok(invalid("This name belongs to a shared folder"));
    }
    let doc = match apply(&docs, &m, now, &folders) {
        DraftResult::Applied(doc) => doc,
        DraftResult::Conflict(current) => {
            return Ok((
                Code::CONFLICT,
                json!({"current":current,"error":"This draft changed elsewhere. Your local version has been kept."}),
            ));
        }
        DraftResult::Invalid(message) => return Ok(invalid(&message)),
        DraftResult::Purged { .. } => bail!("unexpected state"),
    };
    if full && !doc.deleted {
        return Ok((
            Code::INSUFFICIENT_STORAGE,
            json!({"error":"Storage is almost full. This draft was not saved. Keep the text and save it again when there is room."}),
        ));
    }
    if let Some(previous) = old
        && previous.body_revision != doc.body_revision
    {
        snapshot(tx, owner, &previous, now)?;
    }
    save(tx, owner, &doc)?;
    tx.execute(
        "INSERT INTO library_operations VALUES(?,?,?)",
        (owner, &m.operation_id, &digest[..]),
    )?;
    Ok((Code::OK, json!(doc)))
}

fn invalid(reason: &str) -> (Code, Value) {
    (Code::UNPROCESSABLE_ENTITY, json!({"error":reason}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Purge {
    pub(super) targets: Vec<Target>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    pub(super) id: String,
    pub(super) expected_revision: i64,
    pub(super) expected_trashed_at_ms: i64,
}

pub(super) const PURGE_LIMIT: usize = 500;

/// Also part of a deletion of sessions, in the same commit. Includes a
/// draft that is in Trash only because its folder is, named by the time of that
/// move. Any edit, a restored folder and another move refuse it.
pub(super) fn purge(
    tx: &Transaction<'_>,
    owner: &str,
    p: Purge,
    enabled: bool,
) -> Result<(Code, Value)> {
    if !enabled {
        return Ok((
            Code::CONFLICT,
            json!({"error":"Deleting permanently is switched off here. Nothing was deleted."}),
        ));
    }
    ensure!(
        !p.targets.is_empty() && p.targets.len() <= PURGE_LIMIT,
        "invalid batch"
    );
    let mut rows = vec![];
    let mut ids = vec![];
    // Validate the entire batch before deleting anything.
    for t in &p.targets {
        let current = document(tx, owner, &t.id)?;
        let since = match &current {
            Some(doc) if doc.deleted => doc.trashed_at_ms,
            Some(DraftDocument {
                parent_id: Some(folder),
                ..
            }) => trash_waits::since(tx, folder)?,
            _ => None,
        };
        if since != Some(t.expected_trashed_at_ms)
            || current.is_none_or(|doc| doc.revision != t.expected_revision)
        {
            return Ok((
                Code::CONFLICT,
                json!({"error":"Draft changed since Trash was opened"}),
            ));
        }
    }
    for t in p.targets {
        let id = t.id;
        let key = (owner, &id);
        let revision = t.expected_revision + 1;
        tx.execute("DELETE FROM library_documents WHERE owner=? AND id=?", key)?;
        tx.execute("DELETE FROM library_history WHERE owner=? AND id=?", key)?;
        tx.execute(
            "INSERT INTO library_purged VALUES(?,?,?)",
            (owner, &id, revision),
        )?;
        rows.push(json!({"id":id,"revision":revision,"purged":true}));
        ids.push(id);
    }
    Ok((Code::OK, json!({"purged":ids,"entries":rows})))
}

enum Action {
    Session(session::Change),
    List,
    Read(String),
    History(String),
    Snapshot(String, i64),
    Change(DraftMutation),
    Purge(Purge),
}

fn read(tx: &Transaction<'_>, owner: &str, q: Action) -> Result<(Code, Value)> {
    let missing = (Code::NOT_FOUND, json!({"error":"Draft not found"}));
    match q {
        Action::List => {
            let docs = tx
                .prepare("SELECT metadata FROM library_documents WHERE owner=? ORDER BY rowid")?
                .query_map([owner], |r| r.get::<_, Vec<u8>>(0))?
                .map(|v| Ok(serde_json::from_slice::<Value>(&v?)?))
                .collect::<Result<Vec<_>>>()?;
            let purged=tx.prepare("SELECT id,revision FROM library_purged WHERE owner=? ORDER BY rowid DESC LIMIT 500")?
                .query_map([owner],|r|Ok(json!({"id":r.get::<_,String>(0)?,"revision":r.get::<_,i64>(1)?,"purged":true})))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((Code::OK, json!({"entries":docs,"purged":purged})))
        }
        Action::Read(id) => Ok(document(tx, owner, &id)?.map_or(missing, |d| (Code::OK, json!(d)))),
        Action::History(id) => {
            let mut stmt = tx.prepare(
                "SELECT summary FROM library_history WHERE owner=? AND id=? ORDER BY revision DESC",
            )?;
            let mut rows = stmt.query((owner, id))?;
            let mut list = Vec::<DraftSnapshotSummary>::new();
            while let Some(row) = rows.next()? {
                list.push(serde_json::from_slice(row.get_ref(0)?.as_blob()?)?);
            }
            Ok((Code::OK, json!(list)))
        }
        Action::Snapshot(id, revision) => {
            let raw = tx
                .query_row(
                    "SELECT document FROM library_history WHERE owner=? AND id=? AND revision=?",
                    (owner, id, revision),
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?;
            let Some(bytes) = raw else { return Ok(missing) };
            Ok((
                Code::OK,
                json!(serde_json::from_slice::<DraftDocument>(&bytes)?),
            ))
        }
        _ => bail!("read expected"),
    }
}

async fn run(
    State(service): State<Joined>,
    Extension(who): Extension<Caller>,
    headers: HeaderMap,
    q: Action,
) -> Reply {
    let Caller::Person { subject } = who else {
        return Code::FORBIDDEN.into_response();
    };
    let binding = format!("{:x}", Sha256::digest(format!("matrix.gui.off:{subject}")));
    if subject.is_empty()
        || headers.get("matrix-library").and_then(|v| v.to_str().ok()) != Some(&binding)
    {
        return Code::FORBIDDEN.into_response();
    }
    let result = tokio::task::spawn_blocking(move || -> Result<(Code, Value)> {
        let now = i64::try_from((service.now)())?;
        if matches!(q, Action::Change(_) | Action::Purge(_) | Action::Session(_)) {
            ensure!(!service.db.needs_review(), "review required");
        }
        let full = matches!(q, Action::Change(_) | Action::Session(_)) && (service.full)();
        // Edits and history eviction can free pages long before a purge.
        let reply = match q {
            Action::Session(change) => {
                let session = change.session().to_owned();
                let reply = service
                    .db
                    .secure_write_with(|tx| change.apply(&service, tx, &subject, now, full))?;
                if reply.0.is_success() {
                    service.changed(&session);
                }
                reply
            }
            Action::Change(m) => service
                .db
                .secure_write_with(|tx| mutate(tx, &subject, m, now, full))?,
            Action::Purge(p) => service
                .db
                .secure_write_with(|tx| purge(tx, &subject, p, service.erases()))?,
            other => return service.db.read_with(|tx| read(tx, &subject, other)),
        };
        if reply.0.is_success() {
            service.changed("library");
        }
        Ok(reply)
    })
    .await;
    let (code, value) = match result {
        Ok(Ok(pair)) => pair,
        _ => (
            Code::SERVICE_UNAVAILABLE,
            json!({"error":"Could not confirm this draft. Refresh and check its revision."}),
        ),
    };
    (
        code,
        [(header::CACHE_CONTROL, "private, no-store")],
        Json(value),
    )
        .into_response()
}

impl Joined {
    pub(crate) fn library_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        Router::new()
            .route(
                "/v1/drafts/library",
                get(|s, w, h| run(s, w, h, Action::List)),
            )
            .route(
                "/v1/drafts/library/{id}",
                get(|s, w, h, Path(id): Path<String>| run(s, w, h, Action::Read(id))),
            )
            .route(
                "/v1/drafts/library/{id}/history/index",
                get(|s, w, h, Path(id): Path<String>| run(s, w, h, Action::History(id))),
            )
            .route(
                "/v1/drafts/library/{id}/history/{rev}",
                get(|s, w, h, Path((id, rev)): Path<(String, i64)>| {
                    run(s, w, h, Action::Snapshot(id, rev))
                }),
            )
            .route(
                "/v1/drafts/library/mutations",
                post(|s, w, h, Json(m): Json<DraftMutation>| run(s, w, h, Action::Change(m))),
            )
            .route(
                "/v1/drafts/library/session/change",
                post(|s, w, h, Json(q): Json<session::Change>| run(s, w, h, Action::Session(q))),
            )
            .route(
                "/v1/drafts/library/purge",
                post(|s, w, h, Json(p): Json<Purge>| run(s, w, h, Action::Purge(p))),
            )
            .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
            .with_state(self.clone())
    }
}

impl Joined {
    /// Recheck the launch in the same transaction as the page's draft writer.
    pub(crate) fn agent_draft(
        &self,
        owner: &str,
        operation: &str,
        args: Option<Value>,
        authorized: impl FnOnce(&Transaction<'_>) -> Result<bool>,
    ) -> Result<(Code, Value)> {
        let full = (self.full)();
        let result = self.db.secure_write_with(|tx| {
            if !authorized(tx)? {
                return Ok((Code::FORBIDDEN, Value::Null));
            }
            // Outside valid_id's alphabet, so a page mutation cannot occupy this key.
            let receipt = format!("receipt:{operation}");
            let Some(mut input) = args else {
                let id = tx
                    .query_row(
                        "SELECT digest FROM library_operations WHERE owner=? AND operation=?",
                        (owner, receipt),
                        |r| r.get::<_, Vec<u8>>(0),
                    )
                    .optional()?;
                return Ok((
                    Code::OK,
                    match id {
                        Some(id) => {
                            json!({"status":"committed","document_id":String::from_utf8(id)?})
                        }
                        None => json!({"status":"unknown"}),
                    },
                ));
            };
            if !input.is_object()
                || input.get("operation_id").is_some()
                || (input["change"]["type"] == "write"
                    && input["change"].get("attachments").is_none())
                || input["change"].get("source_session_id").is_some()
            {
                return Ok(invalid(
                    "Use write_text for text-only changes. Supply attachments for write.",
                ));
            }
            input["operation_id"] = json!(operation);
            let Ok(m) = serde_json::from_value::<DraftMutation>(input) else {
                return Ok(invalid("Invalid draft change"));
            };
            let id = m.document_id.clone();
            let result = mutate(tx, owner, m, i64::try_from((self.now)())?, full)?;
            if result.0.is_success() {
                tx.execute(
                    "INSERT OR IGNORE INTO library_operations VALUES(?,?,?)",
                    (owner, receipt, id.as_bytes()),
                )?;
            }
            Ok(result)
        })?;
        if result.0.is_success() && result.1.get("status").is_none() {
            self.changed("library");
        }
        Ok(result)
    }
}
