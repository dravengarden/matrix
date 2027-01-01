//! Reading help from the translator that runs beside this service and holds the
//! Torres SDK (`next/translator`). Only a signed-in person who turned it on
//! sends text there, and each agrees to one destination. The page never learns
//! the name under which its text is kept. Nothing
//! here stores a text, and nothing else of the service waits for it.
mod answer;
mod client;
mod erase;
mod settings;
pub(crate) use erase::{forget as forget_session, forget_pin};
pub(crate) use settings::install as install_reader_schema;
#[cfg(test)]
mod tests;
use crate::{http::Caller, preferences::*};
use anyhow::{Result, anyhow, ensure};
use aside::Mutex;
use axum::{
    Extension, Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, Query},
    http::{HeaderMap, Method, StatusCode as Code, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use client::{Client, Work};
use ledger::Journal;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, PoisonError},
};
use tokio::sync::watch;

pub(super) const DOCUMENTS: &str = "/v1/translation/documents";
/// The same at the translator.
const THERE: &str = "/v1/translations";
const SOURCE_LIMIT: usize = 1024 * 1024;
/// JSON escapes can double ordinary text.
pub(super) const DOCUMENT_LIMIT: usize = 2 * SOURCE_LIMIT + 65536;

#[derive(Clone)]
pub(super) struct Settings {
    socket: PathBuf,
    /// The host that the translator sends text to, as the person agreed.
    destination: String,
}
impl Settings {
    /// A fault is named by its field, never by what somebody wrote there.
    pub(super) fn read(raw: &serde_json::Value) -> Result<Self> {
        const FIELDS: [&str; 2] = ["socket", "destination"];
        let given = raw.as_object();
        let given = given.ok_or_else(|| anyhow!("settings_translation is no object"))?;
        ensure!(
            given.keys().all(|name| FIELDS.contains(&name.as_str())),
            "settings_translation has an unknown field"
        );
        let text = |name: &str| match given.get(name) {
            None | Some(serde_json::Value::Null) => {
                Err(anyhow!("settings_translation.{name} is missing"))
            }
            Some(serde_json::Value::String(text)) => Ok(text.clone()),
            Some(_) => Err(anyhow!("settings_translation.{name} is no text")),
        };
        let settings = Self {
            socket: text("socket")?.into(),
            destination: text("destination")?,
        };
        client::check(&settings)?;
        Ok(settings)
    }
}

fn digest(text: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(text.as_ref()))
}
fn person(c: Caller) -> Result<String, Code> {
    match c {
        Caller::Person { subject } => Ok(subject),
        _ => Err(Code::FORBIDDEN),
    }
}

/// What is known of one person's switch.
#[derive(Default)]
struct Choice {
    /// Counts when a change begins and when it ends. An answer of the ledger
    /// counts only when nothing changed since it was asked.
    changes: u64,
    on: Option<bool>,
}

#[derive(Clone)]
struct Reading {
    settings: Settings,
    service: String,
    db: Journal,
    client: Client,
    /// Who turned translation on. Streams and scrolling ask this, not the
    /// ledger. The network thread takes this lock, so nobody holds it while the
    /// ledger works.
    on: Arc<Mutex<BTreeMap<String, Choice>>>,
}

/// None when translation is off, also for want of usable settings.
pub(super) fn routes(
    cfg: &super::Config,
    db: Journal,
    stop: watch::Receiver<bool>,
) -> Result<Option<Router>> {
    let Some(raw) = &cfg.settings_translation else {
        return Ok(None);
    };
    if db.needs_review() {
        return Ok(None);
    }
    let opened = Settings::read(raw).and_then(|settings| {
        let client = Client::open(&settings, stop.clone())?;
        Ok((settings, client))
    });
    let (settings, client) = match opened {
        Ok(opened) => opened,
        Err(why) => {
            eprintln!("translation is off: {why}");
            return Ok(None);
        }
    };
    settings::prepare(&db)?;
    let reading = Reading {
        settings,
        service: cfg.service_id.clone(),
        db,
        client,
        on: Arc::default(),
    };
    tokio::spawn(reading.clone().erase_all(stop));
    Ok(Some(router(reading)))
}

#[derive(serde::Deserialize)]
struct Who {
    reader: String,
}

fn router(reading: Reading) -> Router {
    let state = reading;
    Router::new()
        .route("/v1/settings/translation", get(read).put(write))
        .route("/v1/translation/usage", get(usage))
        .route(
            "/v1/translation/documents",
            post(document).layer(DefaultBodyLimit::max(DOCUMENT_LIMIT)),
        )
        .route("/v1/translation/documents/{id}", delete(leave))
        .route("/v1/translation/documents/{id}/events", get(events))
        .route("/v1/translation/documents/{id}/focus", put(focus))
        .route("/v1/translation/documents/{id}/retranslate", post(again))
        .layer(Extension(state))
}

type Answer = Result<Response, Code>;

fn plain(code: Code, kind: &'static str, body: Body) -> Response {
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    (code, headers, body).into_response()
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T, Code> {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(value)) => Ok(value),
        _ => Err(Code::SERVICE_UNAVAILABLE),
    }
}

async fn read(Extension(r): Extension<Reading>, Extension(c): Extension<Caller>) -> Answer {
    let owner = person(c)?;
    let view =
        blocking(move || r.db.read_with(|tx| settings::view(tx, &r.settings, &owner))).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(view)).into_response())
}

/// What this service spent on translation and may spend, for everybody in it.
async fn usage(Extension(r): Extension<Reading>, Extension(c): Extension<Caller>) -> Answer {
    let owner = r.hidden("person", &person(c)?);
    let reply = (r.client)
        .ask(Work::Usage, Method::GET, "/v1/usage", &owner, None)
        .await?;
    let usage: ReaderUsage = serde_json::from_slice(&reply).map_err(|_| r.client.unreadable())?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(usage)).into_response())
}

async fn write(
    Extension(r): Extension<Reading>,
    Extension(c): Extension<Caller>,
    Extension(auth): Extension<signin::SignIn>,
    headers: HeaderMap,
    Json(q): Json<ReaderWrite>,
) -> Answer {
    let owner = person(c)?;
    let edited = tokio::task::spawn_blocking(move || {
        auth.browser_edit(&headers, &owner, |recent| r.edit(&owner, q, recent()))
    })
    .await
    .map_err(|_| Code::SERVICE_UNAVAILABLE)??;
    let (code, view) = edited.map_err(|_| Code::SERVICE_UNAVAILABLE)?;
    Ok((code, [(header::CACHE_CONTROL, "no-store")], Json(view)).into_response())
}

impl Reading {
    fn edit(&self, owner: &str, q: ReaderWrite, recent: bool) -> Result<(Code, ReaderView)> {
        // Until the change is known to be stored, ask the ledger again.
        let begun = self.choice(owner, |choice| {
            choice.changes += 1;
            choice.on = None;
            choice.changes
        });
        let edited =
            (self.db).write_with(|tx| settings::edit(tx, &self.settings, owner, q, recent));
        self.choice(owner, |choice| {
            // Of two changes at once nobody knows here which one was last.
            let alone = choice.changes == begun;
            let stored = edited.as_ref().ok().filter(|_| alone);
            choice.on = stored.map(|(_, view)| view.values.enabled);
            choice.changes += 1;
        });
        edited
    }
    /// Asks the ledger. Only for a thread that may wait.
    fn look(&self, owner: &str) -> Result<bool> {
        let begun = self.choice(owner, |choice| choice.changes);
        let view = (self.db).read_with(|tx| settings::view(tx, &self.settings, owner))?;
        self.keep(owner, begun, view.values.enabled);
        Ok(view.values.enabled)
    }
    fn keep(&self, owner: &str, begun: u64, on: bool) {
        self.choice(owner, |choice| {
            if choice.changes == begun {
                choice.on = Some(on);
            }
        });
    }
    fn choice<T>(&self, owner: &str, with: impl FnOnce(&mut Choice) -> T) -> T {
        let mut on = self.on.lock().unwrap_or_else(PoisonError::into_inner);
        with(on.entry(owner.to_owned()).or_default())
    }
    fn known(&self, owner: &str) -> Option<bool> {
        let on = self.on.lock().unwrap_or_else(PoisonError::into_inner);
        on.get(owner)?.on
    }
    /// No text leaves for a person who has translation off.
    async fn admit(&self, owner: &str) -> Result<(), Code> {
        let on = match self.known(owner) {
            Some(on) => on,
            None => {
                let (r, owner) = (self.clone(), owner.to_owned());
                blocking(move || r.look(&owner)).await?
            }
        };
        // Final for the page, which a 403 is as well, but this is no matter of rights.
        if on { Ok(()) } else { Err(Code::CONFLICT) }
    }
    /// Stable, and says nothing about whom or what it names.
    fn hidden(&self, what: &str, name: &str) -> String {
        digest(json!(["translation", self.service, what, name]).to_string())
    }
    async fn small(&self, c: Caller, method: Method, path: String, body: Vec<u8>) -> Answer {
        let owner = person(c)?;
        self.admit(&owner).await?;
        let owner = self.hidden("person", &owner);
        (self.client)
            .ask(Work::Small, method, &path, &owner, Some(body))
            .await?;
        Ok(Code::NO_CONTENT.into_response())
    }
}

fn place(id: &str, rest: &str) -> Result<String, Code> {
    if answer::id(id) {
        Ok(format!("{THERE}/{id}{rest}"))
    } else {
        Err(Code::NOT_FOUND)
    }
}
/// Goes into an address there, so it keeps to letters, digits and dashes.
fn reader(name: &str) -> Result<&str, Code> {
    let fits = (1..=100).contains(&name.len())
        && (name.bytes()).all(|b| b.is_ascii_alphanumeric() || b == b'-');
    fits.then_some(name).ok_or(Code::UNPROCESSABLE_ENTITY)
}

async fn document(
    Extension(r): Extension<Reading>,
    Extension(c): Extension<Caller>,
    body: Bytes,
) -> Answer {
    let owner = person(c)?;
    r.admit(&owner).await?;
    let wrong = Code::UNPROCESSABLE_ENTITY;
    let hide = r.clone();
    let person = r.hidden("person", &owner);
    // The service has one thread for everything that does not block.
    let (source, body) = blocking(move || {
        let Ok(q) = serde_json::from_slice::<ReaderDocument>(&body) else {
            return Ok(Err(wrong));
        };
        if q.source.len() > SOURCE_LIMIT {
            return Ok(Err(Code::PAYLOAD_TOO_LARGE));
        }
        if !matches!(q.mode.as_str(), "progressive" | "lazy") || reader(&q.focus.reader).is_err() {
            return Ok(Err(wrong));
        }
        let Some(library) = hide.library(&owner, &q.library, &q.path)? else {
            return Ok(Err(wrong));
        };
        let path = json!([q.library, q.path]).to_string();
        let body = json!({
            "library": library,
            "path": hide.hidden("path", &path),
            "lineage": "reader",
            "revision": q.revision,
            "source": q.source,
            "frontmatter": q.frontmatter.unwrap_or(true),
            "mode": q.mode,
            "focus": q.focus,
        });
        Ok(Ok((q.source, serde_json::to_vec(&body)?)))
    })
    .await??;
    let reply = (r.client)
        .ask(Work::Document, Method::POST, THERE, &person, Some(body))
        .await?;
    let opened = blocking(move || Ok(answer::opened(&reply, &source).ok())).await?;
    let opened = opened.ok_or_else(|| r.client.unreadable())?;
    Ok(plain(Code::OK, "application/json", opened.into()))
}

async fn events(
    Extension(r): Extension<Reading>,
    Extension(c): Extension<Caller>,
    Path(id): Path<String>,
    Query(q): Query<Who>,
) -> Answer {
    let owner = person(c)?;
    r.admit(&owner).await?;
    let path = place(&id, &format!("/events?reader={}", reader(&q.reader)?))?;
    let hidden = r.hidden("person", &owner);
    let client = r.client.clone();
    let wanted = move || r.known(&owner) == Some(true);
    let body = client.stream(&path, &hidden, wanted).await?;
    Ok(plain(Code::OK, "text/event-stream", body))
}

async fn focus(
    Extension(r): Extension<Reading>,
    Extension(c): Extension<Caller>,
    Path(id): Path<String>,
    Json(q): Json<ReaderFocus>,
) -> Answer {
    let path = place(&id, "/focus")?;
    reader(&q.reader)?;
    let body = serde_json::to_vec(&q).map_err(|_| Code::UNPROCESSABLE_ENTITY)?;
    r.small(c, Method::PUT, path, body).await
}

async fn again(
    Extension(r): Extension<Reading>,
    Extension(c): Extension<Caller>,
    Path(id): Path<String>,
    Json(q): Json<ReaderAgain>,
) -> Answer {
    let path = place(&id, "/retranslate")?;
    let body = serde_json::to_vec(&q).map_err(|_| Code::UNPROCESSABLE_ENTITY)?;
    r.small(c, Method::POST, path, body).await
}

/// Also after translation was turned off, or the work there would go on.
async fn leave(
    Extension(r): Extension<Reading>,
    Extension(c): Extension<Caller>,
    Path(id): Path<String>,
    Query(q): Query<Who>,
) -> Answer {
    let owner = r.hidden("person", &person(c)?);
    let path = place(&id, &format!("?reader={}", reader(&q.reader)?))?;
    (r.client)
        .ask(Work::Leave, Method::DELETE, &path, &owner, None)
        .await?;
    Ok(Code::NO_CONTENT.into_response())
}
