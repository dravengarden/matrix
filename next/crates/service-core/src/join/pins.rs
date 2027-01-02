//! A pin names an immutable range in the session transcript. Only the
//! service reads the text. The browser never supplies a snapshot.
use super::*;
use axum::{Extension, Json, Router, http::StatusCode as Code, routing::post};
use rusqlite::{OptionalExtension, Transaction};
use sha2::{Digest, Sha256};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS message_pins(
      id TEXT PRIMARY KEY,session TEXT,first INTEGER,last INTEGER,metadata TEXT,
      UNIQUE(session,first,last)) STRICT;
    CREATE TABLE IF NOT EXISTS presented_files(
      session TEXT NOT NULL, operation TEXT NOT NULL, request TEXT NOT NULL,
      id TEXT NOT NULL UNIQUE, position INTEGER NOT NULL, content TEXT,
      PRIMARY KEY(session,operation), UNIQUE(session,position)) STRICT;",
    )?;
    Ok(())
}
fn snapshot(tx: &Transaction<'_>, s: &str, first: u64, last: u64) -> Result<String> {
    ensure!(
        first > 0 && first <= last && last - first < 8192,
        "invalid range"
    );
    ensure!(tx.query_row("SELECT EXISTS(
        SELECT 1 FROM service_frames f JOIN service_begin b ON b.session=f.session AND b.worker=f.epoch
        JOIN service_end e ON e.session=b.session AND e.worker=b.worker AND e.attempt=b.attempt
        JOIN service_frames t ON t.session=f.session AND t.epoch=f.epoch
        WHERE f.session=? AND f.position=? AND t.position=? AND b.position<f.seq AND t.seq<e.position)",
        (s,first,last),|r|r.get::<_,bool>(0))?,"unfinished message");
    let mut stmt = tx.prepare(
        "SELECT position,frame FROM service_frames JOIN transcript_events USING(session,epoch,seq)
        WHERE session=? AND position BETWEEN ? AND ? ORDER BY position",
    )?;
    let mut rows = stmt.query((s, first, last))?;
    let mut text = String::new();
    let mut message = None;
    while let Some(r) = rows.next()? {
        let pos = r.get::<_, u64>(0)?;
        match body::Body::decode(&r.get::<_, String>(1)?)? {
            body::Body::Text(chunk, id) => {
                if pos == first {
                    message = id;
                } else {
                    ensure!(id == message, "multiple messages");
                }
                text.push_str(&chunk);
                ensure!(text.len() <= 1048576, "message too large");
            }
            body::Body::Observation if pos != first && pos != last => (),
            _ => bail!("expected reply"),
        }
    }
    ensure!(
        !text.trim().is_empty() && text.chars().count() <= 262144,
        "invalid message"
    );
    Ok(text)
}
// Unpin preserves the immutable transcript reference of the open tab.
// Only a separate Delete removes the reference.
fn set_pin(tx: &Transaction<'_>, doc: &mut PinMeta, unpinned: bool) -> Result<()> {
    let current: String = tx.query_row(
        "SELECT metadata FROM message_pins WHERE id=? AND session=?",
        (&doc.id, &doc.session),
        |r| r.get(0),
    )?;
    ensure!(current == serde_json::to_string(doc)?, "pin changed");
    if !unpinned && doc.unpinned == Some(true) {
        let count:u64=tx.query_row("SELECT count(*) FROM message_pins WHERE session=? AND json_extract(metadata,'$.unpinned') IS NOT TRUE",[&doc.session],|r|r.get(0))?;
        ensure!(count < 128, "pin limit reached");
    }
    doc.unpinned = unpinned.then_some(true);
    ensure!(
        tx.execute(
            "UPDATE message_pins SET metadata=? WHERE id=? AND session=?",
            (serde_json::to_string(doc)?, &doc.id, &doc.session)
        )? == 1,
        "missing pin"
    );
    Ok(())
}

impl Joined {
    pub(crate) fn observed_pin(tx: &Transaction<'_>, doc: &PinMeta) -> Result<String> {
        let text = if doc.presentation.is_some() {
            tx.query_row(
                "SELECT content FROM presented_files WHERE session=? AND id=? AND position=?",
                (&doc.session, &doc.id, doc.first),
                |row| row.get::<_, String>(0),
            )?
        } else {
            snapshot(tx, &doc.session, doc.first, doc.last)?
        };
        ensure!(
            doc.digest == format!("{:x}", Sha256::digest(text.as_bytes())),
            "invalid snapshot"
        );
        Ok(text)
    }
    /// The digest of the version before this one.
    pub(crate) fn earlier_pin(tx: &Transaction<'_>, doc: &PinMeta) -> Result<Option<String>> {
        let text: Option<Option<String>> = tx
            .query_row(
                "SELECT content FROM presented_files WHERE id>?1||'/' AND id<?1||'0' AND session=?2
                 ORDER BY position DESC LIMIT 1",
                (&doc.id, &doc.session),
                |r| r.get(0),
            )
            .optional()?;
        Ok(text
            .flatten()
            .and_then(|t| t.strip_prefix(present::EARLIER).map(str::to_owned)))
    }
    fn pin(&self, who: Caller, p: PinMessage) -> Result<PinDetail> {
        ensure!(
            self.owns_session(who, &p.session) && !self.db.needs_review(),
            "not available"
        );
        self.db.write_with(|tx| {
            let s = &p.session;
            let prior = tx
                .query_row(
                    "SELECT metadata FROM message_pins WHERE session=? AND first=? AND last=?",
                    (s, p.first, p.last),
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            if let Some(raw) = prior {
                let mut doc: PinMeta = serde_json::from_str(&raw)?;
                if doc.unpinned == Some(true) {
                    shelved::open(tx,s)?;
                    ensure!(!manage::resting(tx,s)?, "session unavailable");
                    set_pin(tx,&mut doc,false)?;
                }
                return Ok(PinDetail {doc,text:snapshot(tx,s,p.first,p.last)?});
            }
            shelved::open(tx, s)?;
            ensure!(!manage::resting(tx, s)?, "session unavailable");
            let text = snapshot(tx, s, p.first, p.last)?;
            let n = tx.query_row(
                "SELECT count(*) FROM message_pins WHERE session=? AND json_extract(metadata,'$.unpinned') IS NOT TRUE",
                [s],
                |r| r.get::<_, u64>(0),
            )?;
            ensure!(n < 128, "pin limit reached");
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("pin unavailable"))?;
            let doc = PinMeta {
                presentation: None,
                unpinned: None,
                id: format!("n-pin-{:032x}", u128::from_le_bytes(bytes)),
                session: s.clone(),
                first: p.first,
                last: p.last,
                digest: format!("{:x}", Sha256::digest(text.as_bytes())),
                title: text
                    .trim()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .take(80)
                    .collect(),
                created: (self.now)(),
            };
            tx.execute(
                "INSERT INTO message_pins VALUES(?,?,?,?,?)",
                (&doc.id, s, p.first, p.last, serde_json::to_string(&doc)?),
            )?;
            Ok(PinDetail { doc, text })
        })
    }
    fn pins(&self, who: Caller, q: WorkRead) -> Result<PinList> {
        ensure!(self.owns_session(who, &q.session), "missing session");
        self.db.read_with(|tx| {
            let mut stmt = tx
                .prepare("SELECT metadata FROM message_pins WHERE session=? AND json_extract(metadata,'$.unpinned') IS NOT TRUE ORDER BY rowid DESC")?;
            let mut docs = vec![];
            for row in stmt.query_map([q.session], |r| r.get::<_, String>(0))? {
                docs.push(serde_json::from_str(&row?)?);
            }
            Ok(PinList { docs })
        })
    }
    fn toggle_pin(&self, who: Caller, q: PinRead, unpinned: bool) -> Result<PinDetail> {
        let mut detail = self.pinned(who, q, false)?;
        ensure!(!self.db.needs_review(), "unavailable");
        self.db.write_with(|tx| {
            let doc = &mut detail.doc;
            shelved::open(tx, &doc.session)?;
            ensure!(!manage::resting(tx, &doc.session)?, "session unavailable");
            set_pin(tx, doc, unpinned)
        })?;
        Ok(detail)
    }

    fn pinned(&self, who: Caller, q: PinRead, remove: bool) -> Result<PinDetail> {
        let doc: PinMeta = self.db.read_with(|tx| {
            let raw: String = tx.query_row(
                "SELECT metadata FROM message_pins WHERE id=?",
                [&q.id],
                |r| r.get(0),
            )?;
            Ok(serde_json::from_str(&raw)?)
        })?;
        ensure!(self.owns_session(who, &doc.session), "missing session");
        let text = if remove {
            ensure!(!self.db.needs_review(), "unavailable");
            self.db.secure_write_with(|tx| {
                tx.execute("DELETE FROM message_pins WHERE id=?", [&q.id])?;
                // Preserve the operation receipt, never recreate a deleted snapshot.
                tx.execute(
                    "UPDATE presented_files SET content=NULL
                     WHERE id=?1 OR (id>?1||'/' AND id<?1||'0')",
                    [&q.id],
                )?;
                crate::host::forget_pin(tx, &q.id)?;
                Ok(String::new())
            })?
        } else if doc.presentation.is_some() {
            self.db.read_with(|tx| {
                let text: String = tx.query_row(
                    "SELECT content FROM presented_files WHERE session=? AND id=? AND position=?",
                    (&doc.session, &q.id, doc.first),
                    |r| r.get(0),
                )?;
                ensure!(
                    doc.id == q.id
                        && doc.digest == format!("{:x}", Sha256::digest(text.as_bytes())),
                    "invalid snapshot"
                );
                Ok(text)
            })?
        } else {
            self.db
                .read_with(|tx| snapshot(tx, &doc.session, doc.first, doc.last))?
        };
        Ok(PinDetail { doc, text })
    }
    pub(crate) fn pin_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let create = self.clone();
        let list = self.clone();
        let read = self.clone();
        let remove = self.clone();
        let unpin = self.clone();
        let repin = self.clone();
        Router::new()
            .route(
                "/v1/pins",
                post(
                    move |Extension(w): Extension<Caller>, Json(q): Json<PinMessage>| {
                        run(move || create.pin(w, q))
                    },
                ),
            )
            .route(
                "/v1/pins/list",
                post(
                    move |Extension(w): Extension<Caller>, Json(q): Json<WorkRead>| {
                        run(move || list.pins(w, q))
                    },
                ),
            )
            .route(
                "/v1/pins/read",
                post(
                    move |Extension(w): Extension<Caller>, Json(q): Json<PinRead>| {
                        run(move || read.pinned(w, q, false))
                    },
                ),
            )
            .route(
                "/v1/pins/unpin",
                post(
                    move |Extension(w): Extension<Caller>, Json(q): Json<PinRead>| {
                        run(move || unpin.toggle_pin(w, q, true))
                    },
                ),
            )
            .route(
                "/v1/pins/repin",
                post(
                    move |Extension(w): Extension<Caller>, Json(q): Json<PinRead>| {
                        run(move || repin.toggle_pin(w, q, false))
                    },
                ),
            )
            .route(
                "/v1/pins/remove",
                post(
                    move |Extension(w): Extension<Caller>, Json(q): Json<PinRead>| {
                        run(move || remove.pinned(w, q, true))
                    },
                ),
            )
    }
}
async fn run<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<Json<T>, shelved::Refused> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .map(Json)
        .map_err(shelved::conflict)
}
