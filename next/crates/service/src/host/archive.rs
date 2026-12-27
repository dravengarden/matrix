//! Conversations of an earlier system, read-only and for people only.
use crate::http::Caller;
use anyhow::{Result, ensure};
use archive::{Archive, LeftOut, Part, Stream};
use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{
    fs::Metadata,
    os::unix::fs::MetadataExt,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::sync::Semaphore;

/// Large enough that a usual archive needs one page.
const ROWS: usize = 5000;
const ROW_BYTES: usize = 8 * 1024 * 1024;

pub(super) struct Shelf {
    root: PathBuf,
    page: PathBuf,
    opened: Mutex<Option<(Stamp, Arc<Archive>)>>,
    /// A few reads of the disk at a time.
    turns: Semaphore,
}

/// A new export replaces the manifest file.
type Stamp = (u64, u64, u64, i64, i64);

fn stamp(file: &Metadata) -> Stamp {
    (
        file.dev(),
        file.ino(),
        file.len(),
        file.mtime(),
        file.mtime_nsec(),
    )
}

/// The page directory is public. Neither may contain the other.
pub(super) fn apart(root: &std::path::Path, page: &std::path::Path) -> bool {
    !root.starts_with(page) && !page.starts_with(root)
}

impl Shelf {
    pub(super) fn new(root: PathBuf, page: PathBuf) -> Self {
        Self {
            root,
            page,
            opened: Mutex::new(None),
            turns: Semaphore::new(4),
        }
    }

    fn open(&self) -> Result<Arc<Archive>> {
        let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        let now = std::fs::symlink_metadata(self.root.join(archive::MANIFEST))
            .ok()
            .map(|file| stamp(&file));
        if let (Some(now), Some((then, archive))) = (now, &*opened)
            && now == *then
        {
            return Ok(archive.clone());
        }
        *opened = None;
        let archive = Arc::new(Archive::open(&self.root)?);
        ensure!(
            apart(archive.root(), &self.page.canonicalize()?),
            "the archive is inside the public page directory"
        );
        if let Some(now) = now {
            *opened = Some((now, archive.clone()));
        }
        Ok(archive)
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ListQuery {
    after: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PageQuery {
    before: Option<u64>,
    hop: Option<String>,
    child: Option<String>,
}

#[derive(Serialize)]
struct List<'a> {
    digest: &'a str,
    made_ms: u64,
    sessions: &'a [Box<RawValue>],
    /// Continue with `?after=`. Absent on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<&'a str>,
    /// Both only on the first page.
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<&'a RawValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    left_out: Option<&'a [LeftOut]>,
}

#[derive(Serialize)]
struct Known<'a> {
    id: &'a str,
    count: u64,
    digest: &'a str,
}

fn known<'a>(id: &'a str, stream: &'a Stream) -> Known<'a> {
    Known {
        id,
        count: stream.count,
        digest: &stream.digest,
    }
}

fn answer(status: StatusCode, reason: impl Into<String>) -> Response {
    let body = serde_json::json!({ "reason": reason.into() });
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

fn json(value: &impl Serialize) -> Result<Response> {
    let headers = [
        (header::CONTENT_TYPE, "application/json"),
        (header::CACHE_CONTROL, "private, no-store"),
    ];
    Ok((headers, serde_json::to_vec(value)?).into_response())
}

/// Every route goes through here. The caller comes from the sign-in guard.
async fn read(
    shelf: Arc<Shelf>,
    caller: Option<Extension<Caller>>,
    work: impl FnOnce(&Archive) -> Result<Option<Response>> + Send + 'static,
) -> Response {
    match caller {
        Some(Extension(Caller::Person { .. })) => {}
        Some(Extension(Caller::AgentSession { .. })) => {
            return answer(
                StatusCode::FORBIDDEN,
                "only a signed-in person may read this",
            );
        }
        None => return answer(StatusCode::UNAUTHORIZED, "sign-in required"),
    }
    let turn = shelf.turns.acquire().await;
    let source = shelf.clone();
    let result = tokio::task::spawn_blocking(move || work(&*source.open()?)).await;
    drop(turn);
    match result {
        Ok(Ok(Some(response))) => response,
        Ok(Ok(None)) => answer(StatusCode::NOT_FOUND, "not in the archive"),
        Ok(Err(error)) => {
            eprintln!("archive refused: {error}");
            answer(StatusCode::SERVICE_UNAVAILABLE, error.to_string())
        }
        Err(_) => answer(
            StatusCode::SERVICE_UNAVAILABLE,
            "the archive cannot be read",
        ),
    }
}

type Reader = Option<Extension<Caller>>;

async fn list(
    State(shelf): State<Arc<Shelf>>,
    caller: Reader,
    Query(query): Query<ListQuery>,
) -> Response {
    read(shelf, caller, move |archive| {
        let sessions = &archive.manifest.sessions;
        let start = match &query.after {
            None => 0,
            Some(id) => match archive.position(id) {
                Some(at) => at + 1,
                None => return Ok(None),
            },
        };
        let mut end = start;
        let mut bytes = 0;
        while end < sessions.len() && end - start < ROWS {
            bytes += archive.rows[end].get().len();
            if end > start && bytes > ROW_BYTES {
                break;
            }
            end += 1;
        }
        let first = query.after.is_none();
        json(&List {
            digest: &archive.manifest.digest,
            made_ms: archive.manifest.made_ms,
            sessions: &archive.rows[start..end],
            next: (end < sessions.len()).then(|| sessions[end - 1].id.as_str()),
            state: first.then_some(&*archive.state),
            left_out: first.then_some(&archive.manifest.left_out),
        })
        .map(Some)
    })
    .await
}

async fn events(
    State(shelf): State<Arc<Shelf>>,
    caller: Reader,
    Path(session): Path<String>,
    Query(query): Query<PageQuery>,
) -> Response {
    if query.hop.is_some() && query.child.is_some() {
        return answer(StatusCode::UNPROCESSABLE_ENTITY, "give one of hop, child");
    }
    read(shelf, caller, move |archive| {
        let part = match (&query.hop, &query.child) {
            (Some(id), _) => Part::Hop(id),
            (_, Some(id)) => Part::Child(id),
            _ => Part::Main,
        };
        let page = archive.page(&session, part, query.before)?;
        page.map(|page| json(&page)).transpose()
    })
    .await
}

async fn about(
    State(shelf): State<Arc<Shelf>>,
    caller: Reader,
    Path(session): Path<String>,
) -> Response {
    #[derive(Serialize)]
    struct About<'a> {
        count: u64,
        digest: &'a str,
        info: &'a RawValue,
        lineage: Option<&'a RawValue>,
        hops: Vec<&'a String>,
        children: Vec<Known<'a>>,
        messages: &'a [Box<RawValue>],
        notes: &'a [String],
    }
    read(shelf, caller, move |archive| {
        let Some(record) = archive.record(&session)? else {
            return Ok(None);
        };
        json(&About {
            count: record.events.count,
            digest: &record.events.digest,
            info: &record.info,
            lineage: record.lineage.as_deref(),
            hops: record.hops.keys().collect(),
            children: record.children.iter().map(|(id, s)| known(id, s)).collect(),
            messages: &record.messages,
            notes: &record.notes,
        })
        .map(Some)
    })
    .await
}

async fn attachment(
    State(shelf): State<Arc<Shelf>>,
    caller: Reader,
    Path(name): Path<String>,
) -> Response {
    read(shelf, caller, move |archive| {
        let Some(bytes) = archive.attachment(&name)? else {
            return Ok(None);
        };
        let kind = match name.rsplit('.').next() {
            Some("png") => "image/png",
            Some("jpg") => "image/jpeg",
            Some("webp") => "image/webp",
            Some("gif") => "image/gif",
            Some("avif") => "image/avif",
            _ => "application/octet-stream",
        };
        let headers = [
            (header::CONTENT_TYPE, kind),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; sandbox",
            ),
        ];
        Ok(Some((headers, bytes).into_response()))
    })
    .await
}

pub(super) fn routes(shelf: Shelf) -> Router {
    Router::new()
        .route("/v1/archive", get(list))
        .route("/v1/archive/attachments/{name}", get(attachment))
        .route("/v1/archive/{session}", get(events))
        .route("/v1/archive/{session}/about", get(about))
        .with_state(Arc::new(shelf))
}
