//! The original event/image and tool-span lookup, restricted to this
//! worker's current transcript. Existing frames already retain inline bytes.
use super::*;
use axum::{
    Extension, Router,
    extract::Path,
    http::{StatusCode, header},
    response::{IntoResponse, Response as HttpReply},
    routing::get,
};
use base64::{Engine, engine::general_purpose::STANDARD};
const MAX: usize = 8 * 1024 * 1024;
fn collect_image_blocks<'v>(value: &'v Value, out: &mut Vec<&'v Value>) {
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("image") {
                out.push(value);
                return;
            }
            for child in map.values() {
                collect_image_blocks(child, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_image_blocks(item, out);
            }
        }
        _ => {}
    }
}

fn tool_call_id(payload: &Value) -> Option<&str> {
    let update = payload.get("update")?;
    match update.get("sessionUpdate").and_then(Value::as_str)? {
        "tool_call" | "tool_call_update" => update
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty()),
        _ => None,
    }
}

#[derive(Clone)]
pub struct Image {
    name: String,
    media: String,
    bytes: Vec<u8>,
}
/// What the files that a document names hold, read before the write. A file
/// that cannot be shown has the reason instead.
#[derive(Default)]
pub struct Files {
    /// The checkout they were read from.
    pub place: Option<manage::Place>,
    pub images: std::collections::BTreeMap<String, Result<Image, &'static str>>,
}

/// The write stopped, nothing is stored: these files are to be read first.
#[derive(Debug)]
pub struct Wanted {
    pub place: manage::Place,
    pub paths: Vec<String>,
}
impl std::fmt::Display for Wanted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("files to read")
    }
}
impl std::error::Error for Wanted {}

impl Image {
    /// From the format that the Machine found in the bytes.
    pub fn of(media: &str, bytes: Vec<u8>) -> Option<Self> {
        let ext = extension(media)?;
        (!bytes.is_empty() && bytes.len() <= MAX).then(|| Self {
            name: format!("{:x}.{ext}", Sha256::digest(&bytes)),
            media: media.into(),
            bytes,
        })
    }
    pub fn size(&self) -> usize {
        self.bytes.len()
    }
}

fn extension(media: &str) -> Option<&'static str> {
    Some(match media {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => return None,
    })
}

fn block(event: &Value, index: usize) -> Option<Image> {
    let mut blocks = Vec::new();
    collect_image_blocks(event, &mut blocks);
    let b = blocks.get(index)?;
    let src = b
        .get("source")
        .filter(|s| s.get("data").is_some())
        .unwrap_or(b);
    let data = src.get("data")?.as_str()?;
    if data.len() > MAX.div_ceil(3) * 4 {
        return None;
    }
    let media = src
        .get("mimeType")
        .or_else(|| src.get("media_type"))
        .and_then(Value::as_str)
        .unwrap_or("image/png");
    extension(media)?;
    Image::of(media, STANDARD.decode(data).ok()?)
}

fn event_image(tx: &Transaction<'_>, s: &str, seq: u64, index: usize) -> Result<Option<Image>> {
    if seq <= clearing::position(tx, s)? || seq > 9007199254740991 {
        return Ok(None);
    }
    let mut stmt = tx.prepare(
        "SELECT e.frame FROM service_frames f JOIN transcript_events e USING(session,epoch,seq)
 WHERE f.session=? AND f.position=?",
    )?;
    let Some(raw) = stmt
        .query_row((s, seq), |r| r.get::<_, String>(0))
        .optional()?
    else {
        return Ok(None);
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return Ok(None);
    };
    let event = &value["frame"]["event"];
    if let Some(img) = block(event, index) {
        return Ok(Some(img));
    }
    let Some(call) = tool_call_id(event) else {
        return Ok(None);
    };
    let mut stmt=tx.prepare("SELECT e.frame FROM service_frames f JOIN transcript_events e USING(session,epoch,seq)
 WHERE f.session=? AND f.position>? AND f.position<=? AND f.epoch=(SELECT epoch FROM service_frames WHERE session=? AND position=?) ORDER BY f.position DESC")?;
    let mut rows = stmt.query((s, seq, seq + 256, s, seq))?;
    while let Some(r) = rows.next()? {
        let raw = r.get_ref(0)?.as_str()?;
        if !raw.contains("tool_call") {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        let event = &value["frame"]["event"];
        if tool_call_id(event) == Some(call)
            && let Some(img) = block(event, index)
        {
            return Ok(Some(img));
        }
    }
    Ok(None)
}
fn drawn(tx: &Transaction<'_>, caller: &str, name: &str) -> Result<Option<Vec<u8>>> {
    Ok(tx
        .query_row(
            "SELECT body FROM session_images WHERE name=? AND session IN (
             SELECT child FROM agent_calls JOIN agent_image_rounds USING(call)
             WHERE caller=? AND artifacts IS NOT NULL) LIMIT 1",
            (name, caller),
            |r| r.get(0),
        )
        .optional()?)
}
fn refusal(path: &str, message: &str) -> Option<Value> {
    Some(
        json!({"schema":1,"state":"error","error":{"code":"invalid_widget","path":path,"message":message}}),
    )
}
pub(super) fn resolve(
    tx: &Transaction<'_>,
    service: &Joined,
    s: &str,
    doc: &mut Value,
    files: &Files,
) -> Result<Option<Value>> {
    if let Some(refusal) = all_read(tx, service, s, doc, files)? {
        return Ok(Some(refusal));
    }
    let mut images = std::collections::BTreeMap::new();
    let mut total = 0;
    let floor = clearing::position(tx, s)?;
    for i in rules::image_sources(doc) {
        let source = &i.source;
        match source["kind"].as_str() {
            Some("data") => continue,
            Some("artifact") => {
                let name = rules::artifact_name(source["url"].as_str().unwrap_or_default())
                    .unwrap_or_default();
                if !tx.query_row("SELECT EXISTS(SELECT 1 FROM session_images WHERE session=? AND name=? AND position>?)",(s,name,floor),|r|r.get::<_,bool>(0))? {
                    // A picture that an image call drew for this session. Keep
                    // an own copy, so it outlives the session that drew it.
                    let Some(bytes) = drawn(tx, s, name)? else {
                        return Ok(refusal(&format!("{}.url", i.path), "no such artifact"));
                    };
                    images.entry(name.to_owned()).or_insert(Image {
                        name: name.to_owned(),
                        media: "image/png".into(),
                        bytes,
                    });
                }
            }
            Some(kind @ ("event" | "file")) => {
                let img = if kind == "file" {
                    let path = source["path"].as_str().unwrap_or_default();
                    match files.images.get(path).context("file not read")? {
                        Ok(img) => img.clone(),
                        Err(why) => return Ok(refusal(&format!("{}.path", i.path), why)),
                    }
                } else {
                    let seq = source["seq"].as_u64().unwrap_or_default();
                    let index = source["index"].as_u64().unwrap_or(0) as usize;
                    let Some(img) = event_image(tx, s, seq, index)? else {
                        return Ok(refusal(
                            &i.path,
                            &format!("event {seq} of this session has no image {index}"),
                        ));
                    };
                    img
                };
                *doc.pointer_mut(&i.pointer).context("image source")? =
                    json!({"kind":"artifact","url":format!("/api/artifacts/{}",img.name)});
                if !images.contains_key(&img.name) {
                    total += img.bytes.len();
                    if total > 32 * 1024 * 1024 {
                        return Ok(refusal(
                            &i.path,
                            "the widget's images decode to more than 32 MiB together",
                        ));
                    }
                    images.insert(img.name.clone(), img);
                }
            }
            _ => return Ok(refusal(&i.path, "unavailable")),
        }
    }
    if let Err(e) = rules::validate(doc) {
        return Ok(Some(invalid(&e)));
    }
    for img in images.into_values() {
        tx.execute("INSERT INTO session_images VALUES(?,?,(SELECT max(position)+1 FROM service_frames WHERE session=?),?,?) ON CONFLICT(session,name) DO UPDATE SET position=excluded.position",(s,img.name,s,img.media,img.bytes))?;
    }
    Ok(None)
}
/// Every file that the document names was read from the checkout in which the
/// session still is. Otherwise nothing is written and [`Wanted`] names them.
fn all_read(
    tx: &Transaction<'_>,
    service: &Joined,
    s: &str,
    doc: &Value,
    files: &Files,
) -> Result<Option<Value>> {
    let sources = rules::image_sources(doc);
    let mut wanted = sources.iter().filter(|i| i.source["kind"] == "file");
    let Some(first) = wanted.next() else {
        return Ok(None);
    };
    let path = |source: &Value| source["path"].as_str().unwrap_or_default().to_owned();
    let Some(place) = service.document_place(tx, s)? else {
        return Ok(refusal(
            &format!("{}.path", first.path),
            "this session has no worktree to read files from",
        ));
    };
    if let Some(read) = &files.place {
        if (&read.machine, &read.root) != (&place.machine, &place.root) {
            return Ok(refusal(
                "document",
                "the session's worktree changed while reading image files; retry",
            ));
        }
        return Ok(None);
    }
    let mut paths: Vec<_> = wanted.chain([first]).map(|i| path(&i.source)).collect();
    paths.sort_unstable();
    paths.dedup();
    bail!(Wanted { place, paths })
}
impl Joined {
    pub(crate) fn artifact_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let service = self.clone();
        Router::new().route(
            "/v1/images/{name}",
            get(
                move |Extension(who): Extension<Caller>, Path(name): Path<String>| async move {
                    tokio::task::spawn_blocking(move || service.image(who, &name))
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or_else(|| StatusCode::NOT_FOUND.into_response())
                },
            ),
        )
    }
    fn image(&self, who: Caller, name: &str) -> Result<HttpReply> {
        let Caller::Person { subject } = who else {
            bail!("person only")
        };
        let ids = self.db.read_with(|tx| {
            let mut stmt = tx.prepare("SELECT session FROM session_images WHERE name=?")?;
            Ok(stmt
                .query_map([name], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for s in ids {
            if self
                .check_person(&Principal::Person(subject.clone()), &s)
                .is_err()
            {
                continue;
            }
            if let Some((media,bytes))=self.read_open(&s,|tx|{
 Ok(tx.query_row("SELECT media,body FROM session_images WHERE session=? AND name=? AND position>?",(&s,name,clearing::position(tx,&s)?),|r|Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?))).optional()?)
 })?{
 return Ok(([(header::CONTENT_TYPE,media.as_str()),(header::CACHE_CONTROL,"private, no-store"),(header::X_CONTENT_TYPE_OPTIONS,"nosniff")],bytes).into_response())
 }
        }
        bail!("missing")
    }
}
