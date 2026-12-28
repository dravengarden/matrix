//! Immutable signed-in uploads. A PUT never creates a session operation.
use super::*;
use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response as Reply},
    routing::get,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, Transaction};
use sha2::{Digest, Sha256};

pub(crate) const LIMIT: usize = 8 * 1024 * 1024;
const PREFIX: &str = "prompt-sha256:";
fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn reference(text: &str) -> bool {
    text.strip_prefix(PREFIX)
        .is_some_and(|d| d.len() == 64 && d.bytes().all(|c| c.is_ascii_hexdigit()))
}
fn media_ok(media: &str) -> bool {
    media.len() <= 128
        && media.split_once('/').is_some_and(|(a, b)| {
            [a, b].iter().all(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b".+-_".contains(&c))
            })
        })
}
fn person(identity: Option<Extension<Caller>>) -> bool {
    matches!(identity,Some(Extension(Caller::Person{subject})) if !subject.trim().is_empty())
}
fn read(tx: &Transaction<'_>, id: &str) -> Result<(String, Vec<u8>)> {
    let (media, bytes): (String, Vec<u8>) = tx.query_row(
        "SELECT media,data FROM service_uploads WHERE digest=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        media_ok(&media) && !bytes.is_empty() && bytes.len() <= LIMIT && digest(&bytes) == id,
        "invalid upload"
    );
    Ok((media, bytes))
}
async fn put(
    State(db): State<Journal>,
    identity: Option<Extension<Caller>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<UploadReceipt>, StatusCode> {
    if !person(identity) {
        return Err(StatusCode::FORBIDDEN);
    }
    let media = headers
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .filter(|v| media_ok(v))
        .ok_or(StatusCode::UNSUPPORTED_MEDIA_TYPE)?
        .to_owned();
    let bytes = body.len() as u64;
    tokio::task::spawn_blocking(move || {
        if body.is_empty() || digest(&body) != id {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        db.write_with(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO service_uploads(digest,media,data) VALUES(?,?,?)",
                (&id, &media, body.as_ref()),
            )?;
            let stored = read(tx, &id)?;
            ensure!(stored.0 == media && stored.1 == body, "upload conflict");
            Ok(())
        })
        .map_err(|_| StatusCode::CONFLICT)?;
        Ok(Json(UploadReceipt {
            digest: id,
            bytes,
            media,
        }))
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
}
async fn fetch(
    State(db): State<Journal>,
    identity: Option<Extension<Caller>>,
    Path(id): Path<String>,
) -> Result<Reply, StatusCode> {
    if !person(identity) {
        return Err(StatusCode::FORBIDDEN);
    }
    let (media, data) = tokio::task::spawn_blocking(move || db.read_with(|tx| read(tx, &id)))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::NOT_FOUND)?;
    Ok((
        [
            (header::CONTENT_TYPE, media.as_str()),
            (header::CONTENT_DISPOSITION, "attachment"),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; sandbox",
            ),
        ],
        data,
    )
        .into_response())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct More {
    pub text: String,
    pub content: Option<Attachments>,
}
impl More {
    pub(super) fn reference(&self) -> Result<String> {
        Ok(format!("{PREFIX}{}", digest(&serde_json::to_vec(self)?)))
    }
    /// A deletion can have removed an upload that nothing named until now.
    pub(super) fn present(&self, tx: &Transaction<'_>) -> Result<()> {
        for part in self.content.iter().flatten() {
            ensure!(
                tx.prepare("SELECT 1 FROM service_uploads WHERE digest=?")?
                    .exists([&part.digest])?,
                CHANGED
            );
        }
        Ok(())
    }
    pub(super) fn save(&self, tx: &Transaction<'_>, session: &str, id: &str) -> Result<()> {
        self.present(tx)?;
        tx.execute(
            "INSERT INTO service_prompt_more VALUES(?,?,?)",
            (session, id, serde_json::to_vec(self)?),
        )?;
        Ok(())
    }
    fn blocks(&self, tx: &Transaction<'_>) -> Result<Vec<Value>> {
        let mut left = LIMIT;
        let mut result = Vec::new();
        for part in self.content.iter().flatten() {
            let (media, bytes) = read(tx, &part.digest)?;
            left = left
                .checked_sub(bytes.len())
                .context("attachments too large")?;
            let name = &part.name;
            ensure!(
                !name.trim().is_empty()
                    && !name.contains(['/', '\\'])
                    && !name.chars().any(char::is_control),
                "invalid name"
            );
            let data = STANDARD.encode(&bytes);
            let block = match part.r#type {
                UploadKind::Image => {
                    ensure!(
                        matches!(
                            media.as_str(),
                            "image/png" | "image/jpeg" | "image/webp" | "image/gif"
                        ),
                        "unsupported image"
                    );
                    json!({"type":"image","mimeType":media,"data":data})
                }
                UploadKind::File => {
                    let mut uri = String::from("attachment:///");
                    for b in name.bytes() {
                        use std::fmt::Write;
                        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                            uri.push(char::from(b))
                        } else {
                            write!(uri, "%{b:02X}")?;
                        }
                    }
                    let mut r = json!({"uri":uri,"mimeType":media});
                    if media.starts_with("text/")
                        && let Ok(text) = std::str::from_utf8(&bytes)
                    {
                        r["text"] = json!(text)
                    } else {
                        r["blob"] = json!(data)
                    }
                    json!({"type":"resource","resource":r})
                }
            };
            result.push(block);
        }
        ensure!(
            serde_json::to_vec(&result)?.len() < 24 * 1024 * 1024,
            "encoded attachments too large"
        );
        Ok(result)
    }
}
impl Joined {
    pub fn with_uploads(mut self) -> Self {
        self.uploads = true;
        self
    }
    pub fn upload_routes(&self) -> Router {
        if !self.uploads {
            return Router::new();
        }
        Router::new()
            .route("/v1/uploads/{digest}", get(fetch).put(put))
            .layer(DefaultBodyLimit::max(LIMIT))
            .with_state(self.db.clone())
    }
    pub(super) fn prepare_more(&self, caller: &Principal, r: &Request) -> Result<Option<More>> {
        let (text, content) = match r {
            Request::Create(c) if c.first.is_some() => {
                (c.first.as_deref().unwrap_or_default(), None)
            }
            Request::Prompt(p) => (p.text.as_str(), p.content.clone()),
            Request::SaveDraft(p) => (p.text.as_str(), p.content.clone()),
            _ => return Ok(None),
        };
        if content.is_none() && text.chars().count() <= 8192 && !reference(text) {
            return Ok(None);
        }
        ensure!(
            self.uploads && caller.signed_in(),
            "not accepted: uploads or long prompts unavailable"
        );
        let more = More {
            text: text.to_owned(),
            content,
        };
        self.db
            .read_with(|tx| more.blocks(tx))
            .context("not accepted: invalid, missing or oversized attachment")?;
        Ok(Some(more))
    }
    pub(super) fn more(&self, session: &str, id: &str, source: &str) -> Result<Option<More>> {
        if !reference(source) {
            return Ok(None);
        }
        // Older ledgers stored literal digest-shaped prompts inline.
        // Only a matching session and prompt row identifies external text.
        let raw: Option<Vec<u8>> = self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT body FROM service_prompt_more WHERE session=? AND id=?",
                    (session, id),
                    |r| r.get(0),
                )
                .optional()?)
        })?;
        let Some(raw) = raw else { return Ok(None) };
        let more: More = serde_json::from_slice(&raw)?;
        ensure!(more.reference()? == source, "prompt receipt mismatch");
        Ok(Some(more))
    }
    pub(super) fn prompt_action(
        &self,
        session: &str,
        id: &str,
        source: &str,
        intake: Option<&Intake>,
    ) -> Result<machine_link::Action> {
        let prior = if intake.is_some_and(|i| i.id == id) {
            None
        } else {
            self.more(session, id, source)?
        };
        let more = prior
            .as_ref()
            .or_else(|| intake.filter(|i| i.id == id)?.more.as_ref());
        let text = self.effective_text(session, id, more.map_or(source, |m| &m.text))?;
        let blocks = if let Some(m) = more {
            ensure!(self.uploads, "uploads disabled");
            self.db.read_with(|tx| m.blocks(tx))?
        } else {
            Vec::new()
        };
        Ok(machine_link::Action::Prompt(machine_link::Prompt::new(
            text, blocks,
        )))
    }
}
