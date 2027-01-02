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

pub(crate) const LIMIT: usize = FRAME;
// The old browser sent the content array inside one WebSocket frame
// (16 MiB by default). Keep reading existing escaped text up to the
// previous encoded bound, including drafts restored from an older copy.
const FRAME: usize = 16 * 1024 * 1024;
const PREFIX: &str = "prompt-sha256:";
fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
pub(super) fn reference(text: &str) -> bool {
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
pub(super) fn read(tx: &Transaction<'_>, id: &str) -> Result<(String, Vec<u8>)> {
    let (media, bytes): (String, Vec<u8>) = tx.query_row(
        "SELECT media,data FROM service_uploads WHERE digest=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        media_ok(&media) && !bytes.is_empty() && bytes.len() <= FRAME && digest(&bytes) == id,
        "invalid upload"
    );
    Ok((media, bytes))
}
/// A file of a message between sessions, which no page uploaded. Also whether
/// nobody had it before, and whether the session did not.
pub(super) fn keep(
    tx: &Transaction<'_>,
    scope: Option<&transfer::Scope>,
    media: &str,
    data: &[u8],
) -> Result<(String, bool, bool)> {
    ensure!(
        media_ok(media) && !data.is_empty() && data.len() <= LIMIT,
        "not accepted: invalid or oversized attachment"
    );
    let id = digest(data);
    let stored = tx.execute(
        "INSERT OR IGNORE INTO service_uploads(digest,media,data) VALUES(?,?,?)",
        (&id, media, data),
    )? == 1;
    ensure!(
        read(tx, &id)?.0 == media,
        "not accepted: this file is known with another media type"
    );
    let mut bound = false;
    if let Some(scope) = scope {
        scope.open(tx)?;
        bound = !scope.bound(tx, &id)?;
        scope.bind(tx, &id, data.len() as u64)?;
    }
    Ok((id, stored, bound))
}

async fn put(
    State(service): State<Joined>,
    identity: Option<Extension<Caller>>,
    slot: Option<Extension<Arc<tokio::sync::OwnedSemaphorePermit>>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<UploadReceipt>, shelved::Refused> {
    let bytes = body.len() as u64;
    tasks::blocking(move || {
        let _slot = slot;
        let scope = service.transfer_header(identity.as_ref().map(|x| &x.0), &headers)?;
        let media = headers
            .get(header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .filter(|v| media_ok(v))
            .ok_or(StatusCode::UNSUPPORTED_MEDIA_TYPE)?
            .to_owned();
        if body.is_empty() || digest(&body) != id {
            return Err(StatusCode::UNPROCESSABLE_ENTITY.into());
        }
        let full = (service.full)();
        service
            .db
            .write_with(|tx| {
                if let Some(scope) = &scope {
                    if scope.bound(tx, &id)? {
                        let stored = read(tx, &id)?;
                        ensure!(stored.0 == media && stored.1 == body, "operation conflict");
                        return Ok(());
                    }
                    scope.open(tx)?;
                }
                // A file that is here already needs no room.
                ensure!(
                    !full
                        || tx
                            .prepare("SELECT 1 FROM service_uploads WHERE digest=?")?
                            .exists([&id])?,
                    shelved::FULL
                );
                tx.execute(
                    "INSERT OR IGNORE INTO service_uploads(digest,media,data) VALUES(?,?,?)",
                    (&id, &media, body.as_ref()),
                )?;
                let stored = read(tx, &id)?;
                ensure!(stored.0 == media && stored.1 == body, "operation conflict");
                if let Some(scope) = scope {
                    scope.bind(tx, &id, bytes)?;
                }
                Ok(())
            })
            .map_err(shelved::conflict)?;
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
    State(service): State<Joined>,
    identity: Option<Extension<Caller>>,
    slot: Option<Extension<Arc<tokio::sync::OwnedSemaphorePermit>>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Reply, StatusCode> {
    let cached = service.link_owner.is_some()
        && headers
            .get(header::IF_NONE_MATCH)
            .is_some_and(|v| v.as_bytes() == format!("\"{id}\"").as_bytes());
    let (media, data) = tasks::blocking(move || {
        let _slot = slot;
        let scope = service.transfer_header(identity.as_ref().map(|x| &x.0), &headers)?;
        service
            .db
            .read_with(|tx| {
                if let Some(scope) = &scope {
                    scope.require(tx, &id)?;
                }
                read(tx, &id)
            })
            .map_err(|_| StatusCode::NOT_FOUND)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
    if cached {
        return Ok((
            StatusCode::NOT_MODIFIED,
            [
                (header::CACHE_CONTROL, "private, no-store"),
                (header::CONTENT_TYPE, media.as_str()),
            ],
        )
            .into_response());
    }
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
        self.content_blocks(tx, false, FRAME)
    }
    pub(super) fn preview_blocks(&self, tx: &Transaction<'_>) -> Result<Vec<Value>> {
        self.content_blocks(tx, true, FRAME)
    }
    fn content_blocks(
        &self,
        tx: &Transaction<'_>,
        preview: bool,
        limit: usize,
    ) -> Result<Vec<Value>> {
        let mut left = limit;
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
                        if b.is_ascii_alphanumeric()
                            || b"-._~".contains(&b)
                            || (preview && b"!'()*".contains(&b))
                        {
                            uri.push(char::from(b))
                        } else {
                            write!(uri, "%{b:02X}")?;
                        }
                    }
                    let mut r = json!({"uri":uri,"mimeType":media});
                    if !preview
                        && media.starts_with("text/")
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
        let encoded = serde_json::to_vec(&result)?.len();
        ensure!(
            encoded < 24 * 1024 * 1024
                && (preview || limit - left <= 8 * 1024 * 1024 || encoded <= FRAME),
            "encoded attachments too large"
        );
        Ok(result)
    }
}
impl Joined {
    pub(crate) fn with_link(mut self, owner: &str) -> Result<Self> {
        // A copy has what the main installed.
        if self.uploads && self.copied.is_none() && !self.db.needs_review() {
            self.db.write_with(transfer::install)?;
        }
        self.link_owner = Some(owner.into());
        Ok(self)
    }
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
            .with_state(self.clone())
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
        let scope = match caller {
            Principal::Person(subject) if self.link_owner.is_some() && more.content.is_some() => {
                let (_, session) = r.key().context("missing session")?;
                Some(
                    self.transfer(subject, session)
                        .context("not accepted: inaccessible attachment")?,
                )
            }
            _ => None,
        };
        self.db
            .read_with(|tx| {
                if let Some(scope) = &scope {
                    for part in more.content.iter().flatten() {
                        scope.require(tx, &part.digest)?;
                    }
                }
                more.blocks(tx)
            })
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
        let mut text = text;
        let sender = self.command_sender(session, id, intake)?;
        // The first text of a new session, whoever asked for it.
        let opens = control::is_message(id)
            && id.strip_prefix("command:") == Some(self.registration(session)?.creation.as_str());
        // The links stand first, where the claim looks for them.
        self.open_renewed(session, &mut text)?;
        if (sender.signed_in() || control::is_message(id))
            && !intake.is_some_and(|i| i.id == id && i.notice.is_some())
        {
            self.db
                .read_with(|tx| linked::attach(tx, session, &mut text))?;
        }
        let blocks =
            if matches!(sender, Principal::Agent(_)) && more.is_some_and(|m| m.content.is_none()) {
                // Validated long call text has no attachment to resolve. Do not
                // require the upload offer or grant any access to upload bytes.
                Vec::new()
            } else if let Some(m) = more {
                ensure!(self.uploads, "uploads disabled");
                self.db.read_with(|tx| m.blocks(tx))?
            } else {
                Vec::new()
            };
        if opens && let Some(goal) = self.registration(session)?.delegation.and_then(|d| d.goal) {
            ensure!(
                blocks.is_empty(),
                "delegated creation cannot carry attachments"
            );
            return Ok(machine_link::Action::Prompt(machine_link::Prompt::Goal {
                text,
                goal,
            }));
        }
        Ok(machine_link::Action::Prompt(machine_link::Prompt::new(
            text, blocks,
        )))
    }
}
