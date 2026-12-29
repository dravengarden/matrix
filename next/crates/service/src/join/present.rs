//! The authenticated worker supplies a relative name. Only the Machine
//! supplies bytes. One transaction records the snapshot, receipt and card.
use super::*;
use machine_link::Session;
use rusqlite::{OptionalExtension, Transaction};
use sha2::{Digest, Sha256};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    source: Source,
    title: Option<String>,
    summary: Option<String>,
    #[serde(default)]
    request_feedback: bool,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    kind: String,
    path: String,
    revision_label: Option<String>,
}

pub(crate) struct Capture {
    pub place: manage::Place,
    pub path: String,
    binding: Session,
    operation: String,
    digest: String,
    doc: Document,
}

/// A definite refusal before writing, distinct from a lost commit result.
#[derive(Debug)]
pub(crate) struct NoRoom;

impl std::fmt::Display for NoRoom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(shelved::FULL)
    }
}
impl std::error::Error for NoRoom {}

pub(crate) enum Prepared {
    Found(Value),
    Read(Box<Capture>),
}

fn reply(id: &str) -> Value {
    json!({"schema":1,"state":"ok","value":{"status":"committed","doc_id":id,"card":"committed"}})
}

fn prior(tx: &Transaction<'_>, s: &str, op: &str, expected: Option<&str>) -> Result<Option<Value>> {
    let found: Option<(String, String)> = tx
        .query_row(
            "SELECT request,id FROM presented_files WHERE session=? AND operation=?",
            (s, op),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((digest, id)) = found else {
        return Ok(None);
    };
    ensure!(expected.is_none_or(|e| e == digest), "operation conflict");
    Ok(Some(reply(&id)))
}

impl Joined {
    fn document_place(&self, tx: &Transaction<'_>, binding: &Session) -> Result<manage::Place> {
        let s = &binding.launch.session_id;
        let view = machine::view(tx, s)?.context("worker unavailable")?;
        ensure!(
            view.binding == *binding
                && binding.worker.is_some()
                && !view.exited
                && !view.held
                && !view.crashed
                && !view.worker_fault
                && !view.unreachable
                && !view.uncertain_effect,
            "worker changed"
        );
        let reg = Self::registration_in(tx, s)?.context("session unavailable")?;
        ensure!(
            reg.provider == binding.launch.provider
                && !reg.owner.automated()
                && !manage::resting(tx, s)?
                && !clearing::waits(tx, s)?,
            "session unavailable"
        );
        shelved::open(tx, s)?;
        Self::place_in(tx, s, &self.offers.tree)?.context("checkout unavailable")
    }

    pub(crate) fn prepare_document(
        &self,
        binding: Session,
        operation: String,
        args: Option<Value>,
    ) -> Result<Prepared> {
        ensure!(
            crate::id("operation", &operation).is_ok() && !self.db.needs_review(),
            "invalid operation"
        );
        let s = &binding.launch.session_id;
        self.db.read_with(|tx| {
            let place = self.document_place(tx, &binding)?;
            let Some(args) = args else {
                let value = match prior(tx, s, &operation, None)? {
                    Some(result) => json!({
                        "status":"finished", "doc_id":result["value"]["doc_id"],
                        "card":"committed", "result":result
                    }),
                    None => json!({"status":"unknown"}),
                };
                return Ok(Prepared::Found(
                    json!({"schema":1,"state":"ok","value":value}),
                ));
            };
            let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&args)?));
            if let Some(done) = prior(tx, s, &operation, Some(&digest))? {
                return Ok(Prepared::Found(done));
            }
            ensure!(!(self.full)(), NoRoom);
            let doc: Document = serde_json::from_value(args)?;
            let path = doc.source.path.clone();
            ensure!(
                doc.source.kind == "workspace_file"
                    && path.len() <= 1024
                    && !path.trim().is_empty()
                    && !path.contains(['\\', ':'])
                    && !path.chars().any(char::is_control)
                    && path.split('/').all(|p| !matches!(p, "" | "." | "..")),
                "invalid path"
            );
            let label = |t: &str, max| {
                !t.trim().is_empty() && t.len() <= max && !t.chars().any(char::is_control)
            };
            ensure!(
                doc.title.as_ref().is_none_or(|t| label(t, 256))
                    && doc
                        .source
                        .revision_label
                        .as_ref()
                        .is_none_or(|t| label(t, 128))
                    && doc
                        .summary
                        .as_ref()
                        .is_none_or(|t| t.len() <= 2048 && !t.contains('\0')),
                "invalid title or summary"
            );
            Ok(Prepared::Read(Box::new(Capture {
                place,
                path,
                binding: binding.clone(),
                operation,
                digest,
                doc,
            })))
        })
    }

    pub(crate) fn save_document(&self, c: Capture, text: String) -> Result<Value> {
        let s = &c.binding.launch.session_id;
        ensure!(
            !self.db.needs_review() && !text.trim().is_empty() && text.chars().count() <= 262144,
            "invalid document"
        );
        let result = self.db.write_with(|tx| {
            let place = self.document_place(tx, &c.binding)?;
            ensure!(
                place.root == c.place.root && place.machine == c.place.machine,
                "checkout changed"
            );
            if let Some(done) = prior(tx, s, &c.operation, Some(&c.digest))? {
                return Ok(done);
            }
            // Room can disappear while the Machine reads the file.
            ensure!(!(self.full)(), NoRoom);
            let count: u64 = tx.query_row(
                "SELECT count(*) FROM message_pins WHERE session=?
                 AND json_extract(metadata,'$.unpinned') IS NOT TRUE",
                [s],
                |r| r.get(0),
            )?;
            ensure!(count < 128, "pin limit reached");
            let position: u64 = tx.query_row(
                "SELECT coalesce(max(position),0)+1 FROM service_frames WHERE session=?",
                [s],
                |r| r.get(0),
            )?;
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("pin unavailable"))?;
            let id = format!("n-pin-{:032x}", u128::from_le_bytes(bytes));
            let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
            let title = c
                .doc
                .title
                .clone()
                .unwrap_or_else(|| c.path.chars().take(256).collect());
            let doc = PinMeta {
                session: s.clone(),
                first: position,
                last: position,
                created: (self.now)(),
                id: id.clone(),
                title,
                unpinned: None,
                presentation: Some(Presentation {
                    path: c.path,
                    feedback: c.doc.request_feedback,
                    agent_title: c.doc.title.is_some(),
                    summary: c.doc.summary,
                    revision: c
                        .doc
                        .source
                        .revision_label
                        .unwrap_or_else(|| format!("Snapshot {}", &digest[..12])),
                }),
                digest,
            };
            // NULL ranges cannot collide with or be selected as reply pins.
            tx.execute(
                "INSERT INTO message_pins VALUES(?,?,NULL,NULL,?)",
                (&id, s, serde_json::to_string(&doc)?),
            )?;
            tx.execute(
                "INSERT INTO presented_files VALUES(?,?,?,?,?,?)",
                (s, c.operation, c.digest, &id, position, text),
            )?;
            tx.execute(
                "INSERT INTO service_frames VALUES(?,?,'',?,?,'presentation')",
                (s, position, position, doc.created),
            )?;
            Ok(reply(&id))
        })?;
        self.changed(s);
        Ok(result)
    }
}
