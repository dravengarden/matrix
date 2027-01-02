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
    /// Present again under the same document ID.
    update_doc_id: Option<String>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    kind: String,
    path: Option<String>,
    change_id: Option<String>,
    uri: Option<String>,
    message_id: Option<String>,
    revision_label: Option<String>,
}

pub enum Origin {
    /// A file, which only the Machine can read.
    Checkout(manage::Place),
    /// A message, already read from the transcript, and whether anything
    /// follows it there. If not, more of it may be on its way.
    Transcript(String, bool),
}

pub struct Capture {
    pub origin: Origin,

    binding: Session,
    operation: String,
    digest: String,
    doc: Document,
}

/// A definite refusal before writing, distinct from a lost commit result.
#[derive(Debug)]
pub struct NoRoom;

impl std::fmt::Display for NoRoom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(shelved::FULL)
    }
}
impl std::error::Error for NoRoom {}

pub enum Prepared {
    Found(Value),
    Read(Box<Capture>),
}

/// An earlier version of a document has its row under `<pin>/<position>`.
/// Of its text only the digest stays, and its card shows the newest version.
pub(super) const EARLIER: &str = "sha256:";

/// The most events and bytes of a transcript read for one message.
const EVENTS: u64 = 8192;
const BYTES: u64 = 16 << 20;

/// The first event of the message with this ID, newest events first.
fn beginning(tx: &Transaction<'_>, s: &str, id: &str) -> Result<Option<u64>> {
    let mut stmt = tx.prepare(
        "SELECT position,octet_length(frame),instr(frame,?2)>0,frame
         FROM service_frames JOIN transcript_events USING(session,epoch,seq)
         WHERE session=?1 ORDER BY position DESC LIMIT ?3",
    )?;
    let mut rows = stmt.query((s, json!(id).to_string(), EVENTS))?;
    let (mut found, mut bytes, mut count) = (None, 0, 0);
    while let Some(row) = rows.next()? {
        bytes += row.get::<_, u64>(1)?;
        count += 1;
        if bytes > BYTES {
            return Ok(None);
        }
        if row.get(2)?
            && let body::Body::Text(_, Some(Value::String(name))) =
                body::Body::decode(&row.get::<_, String>(3)?)?
            && name == id
        {
            found = Some(row.get(0)?);
            continue;
        }
        if found.is_some()
            && !matches!(
                body::Body::said(&row.get::<_, String>(3)?)?,
                body::Said::Aside
            )
        {
            return Ok(found);
        }
    }
    // With more events before these the message may have begun earlier.
    Ok(found.filter(|_| count < EVENTS))
}

/// The text of an assistant message, also while its turn still runs. A place
/// in the transcript names a message that has no ID of its own.
fn message(tx: &Transaction<'_>, s: &str, id: &str) -> Result<Option<(String, bool)>> {
    let first = match id.strip_prefix(s).and_then(|tail| tail.strip_prefix(':')) {
        Some(position) => position.parse().ok(),
        None => beginning(tx, s, id)?,
    };
    let Some(first) = first else { return Ok(None) };
    let mut stmt = tx.prepare(
        "SELECT position,frame FROM service_frames JOIN transcript_events USING(session,epoch,seq)
         WHERE session=? AND position>=? ORDER BY position LIMIT ?",
    )?;
    let mut rows = stmt.query((s, first, EVENTS))?;
    let (mut text, mut name, mut ended) = (String::new(), None, false);
    while let Some(row) = rows.next()? {
        let start = row.get::<_, u64>(0)? == first;
        let raw: String = row.get(1)?;
        match body::Body::said(&raw)? {
            body::Said::Text(chunk, id) if start || (id == name && !text.is_empty()) => {
                name = id;
                text.push_str(&chunk);
                ensure!(
                    text.len() <= 1_048_576,
                    Failure::invalid("The message is too large to present")
                );
            }
            body::Said::Aside
                if !start && matches!(body::Body::decode(&raw)?, body::Body::Observation) => {}
            _ => {
                ended = true;
                break;
            }
        }
    }
    Ok((!text.trim().is_empty()).then_some((text, ended)))
}

/// The document that `update_doc_id` names, if this session has it.
fn updated(tx: &Transaction<'_>, s: &str, id: Option<&str>) -> Result<Option<PinMeta>> {
    let Some(id) = id else { return Ok(None) };
    let raw: Option<String> = tx
        .query_row(
            "SELECT metadata FROM message_pins WHERE id=? AND session=?",
            (id, s),
            |r| r.get(0),
        )
        .optional()?;
    let raw = raw.ok_or(Failure("not_found", MISSING))?;
    Ok(Some(serde_json::from_str(&raw)?))
}

fn reply(id: &str) -> Value {
    let id = id.split('/').next().unwrap_or(id);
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
    ensure!(
        expected.is_none_or(|e| e == digest),
        Failure(
            "operation_conflict",
            "Use the original operation with identical input"
        )
    );
    Ok(Some(reply(&id)))
}

impl Joined {
    fn document_open(tx: &Transaction<'_>, binding: &Session) -> Result<()> {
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
        shelved::open(tx, s)
    }

    /// The checkout whose files this session may read, if its Machine shows them.
    pub(crate) fn document_place(
        &self,
        tx: &Transaction<'_>,
        s: &str,
    ) -> Result<Option<manage::Place>> {
        Self::place_in(tx, s, &self.offers.tree)
    }

    pub fn prepare_document(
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
            Self::document_open(tx, &binding)?;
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
            let mut doc: Document = serde_json::from_value(args).map_err(|_| {
                Failure::invalid(
                    "Use the docs.present source and presentation fields from help:docs",
                )
            })?;
            doc.locate()?;
            doc.validate()?;
            updated(tx, s, doc.update_doc_id.as_deref())?;
            let origin = match &doc.source.message_id {
                Some(id) => {
                    let (text, ended) = message(tx, s, id)?.ok_or(Failure("not_found", MISSING))?;
                    Origin::Transcript(text, ended)
                }
                None => Origin::Checkout(
                    self.document_place(tx, s)?
                        .context("checkout unavailable")?,
                ),
            };
            Ok(Prepared::Read(Box::new(Capture {
                origin,
                binding: binding.clone(),
                operation,
                digest,
                doc,
            })))
        })
    }

    pub fn save_document(&self, c: Capture, text: String) -> Result<Value> {
        let s = &c.binding.launch.session_id;
        let message = c.doc.source.message_id.as_ref();
        let path = match (message, c.doc.source.path) {
            (Some(id), _) => format!("{MESSAGE}{id}"),
            (None, path) => path.context("unresolved source")?,
        };
        ensure!(
            !self.db.needs_review() && !text.trim().is_empty() && text.chars().count() <= 262144,
            "invalid document"
        );
        let result = self.db.write_with(|tx| {
            Self::document_open(tx, &c.binding)?;
            if let Origin::Checkout(read) = &c.origin {
                let place = self.document_place(tx, s)?.context("checkout unavailable")?;
                ensure!(
                    place.root == read.root && place.machine == read.machine,
                    "checkout changed"
                );
            }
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
            let old = updated(tx, s, c.doc.update_doc_id.as_deref())?;
            ensure!(
                count < 128 || old.as_ref().is_some_and(|d| d.unpinned != Some(true)),
                Failure("limit_reached", "This session already has 128 pinned documents")
            );
            let position: u64 = tx.query_row(
                "SELECT coalesce(max(position),0)+1 FROM service_frames WHERE session=?",
                [s],
                |r| r.get(0),
            )?;
            let id = match &old {
                Some(doc) => doc.id.clone(),
                None => {
                    let mut bytes = [0; 16];
                    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("pin unavailable"))?;
                    format!("n-pin-{:032x}", u128::from_le_bytes(bytes))
                }
            };
            let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
            let title = c.doc.title.clone().unwrap_or_else(|| {
                let name = match message {
                    Some(_) => text
                        .lines()
                        .find_map(|line| line.strip_prefix("# ").map(str::trim))
                        .filter(|name| !name.is_empty())
                        .unwrap_or("Assistant message"),
                    None => path.rsplit('/').next().unwrap_or(&path),
                };
                name.chars().filter(|c| !c.is_control()).take(256).collect()
            });
            let now = (self.now)();
            let doc = PinMeta {
                session: s.clone(),
                first: position,
                last: position,
                created: old.as_ref().map_or(now, |d| d.created),
                id: id.clone(),
                title,
                unpinned: None,
                presentation: Some(Presentation {
                    path,
                    feedback: c.doc.request_feedback,
                    agent_title: c.doc.title.is_some(),
                    summary: c.doc.summary,
                    revision: c
                        .doc
                        .source
                        .revision_label
                        .unwrap_or_else(|| {
                            if message.is_some() { "Message" } else { "Working tree" }.into()
                        }),
                }),
                digest,
            };
            if let Some(old) = &old {
                tx.execute(
                    "UPDATE presented_files SET id=id||'/'||position,content=? WHERE session=? AND id=?",
                    (format!("{EARLIER}{}", old.digest), s, &id),
                )?;
            }
            // NULL ranges cannot collide with or be selected as reply pins.
            tx.execute(
                "INSERT INTO message_pins VALUES(?1,?2,NULL,NULL,?3)
                 ON CONFLICT(id) DO UPDATE SET first=NULL,last=NULL,metadata=?3",
                (&id, s, serde_json::to_string(&doc)?),
            )?;
            tx.execute(
                "INSERT INTO presented_files VALUES(?,?,?,?,?,?)",
                (s, c.operation, c.digest, &id, position, text),
            )?;
            tx.execute(
                "INSERT INTO service_frames VALUES(?,?,'',?,?,'presentation')",
                (s, position, position, now),
            )?;
            Ok(reply(&id))
        })?;
        self.changed(s);
        Ok(result)
    }
}

const MISSING: &str = "Pinned doc, Session or source not found";
/// The path of a presented message. No path in a checkout has a colon.
pub(crate) const MESSAGE: &str = "message:";

// The same source contract as pinned_docs/source and spec_review at 444e09200a.
#[derive(Debug)]
pub struct Failure(pub &'static str, pub &'static str);
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.1)
    }
}
impl std::error::Error for Failure {}
impl Failure {
    fn invalid(message: &'static str) -> Self {
        Self("invalid_argument", message)
    }
}
fn valid_change_id(id: &str) -> bool {
    id.strip_prefix("chg-").is_some_and(|id| {
        id.len() == 6
            && id
                .bytes()
                .all(|ch| b"0123456789abcdefghjkmnpqrstvwxyz".contains(&ch))
    })
}

/// The change whose specification has this path.
pub(crate) fn change_of(path: &str) -> Option<&str> {
    change_id(change_dir(path)?)
}

// Same directory identity as Vasco's contract, not a fuzzy substring match.
fn change_id(dir: &str) -> Option<&str> {
    let name = dir.strip_prefix("specs/changes/")?;
    let id = name.get(..10)?;
    let slug = name.get(10..)?.strip_prefix('-')?;
    (valid_change_id(id)
        && slug.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        }))
    .then_some(id)
}

fn change_dir(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("specs/changes/")?;
    let (name, _) = rest.split_once('/')?;
    let dir = &path[..("specs/changes/".len() + name.len())];
    change_id(dir).map(|_| dir)
}
fn clean_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.contains('\\')
        && !path.contains(':')
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case(".git"))
        && !matches!(path.split('/').next(), Some("projects"))
}

impl Document {
    /// A resource is the specification of a change or a file.
    fn locate(&mut self) -> Result<()> {
        let source = &mut self.source;
        if source.kind != "resource" {
            return Ok(());
        }
        let uri = match (
            &source.uri,
            &source.path,
            &source.change_id,
            &source.message_id,
        ) {
            (Some(uri), None, None, None) => uri.trim().to_owned(),
            _ => {
                return Err(Failure::invalid(
                    "Supply only uri (and optional revision_label) for kind=resource",
                )
                .into());
            }
        };
        ensure!(
            uri.len() <= 1024 && clean_path(&uri),
            Failure::invalid(
                "Resource URI does not match any active review driver or workspace path"
            )
        );
        let spec = match change_dir(&uri) {
            Some(dir) => (uri == format!("{dir}/spec.md")).then(|| uri.clone()),
            None => change_id(&uri).map(|_| format!("{uri}/spec.md")),
        };
        source.kind = if spec.is_some() {
            "vasco_spec"
        } else {
            "workspace_file"
        }
        .into();
        source.path = Some(spec.unwrap_or(uri));
        source.uri = None;
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        let source = &self.source;
        let (path, change) = (source.path.is_some(), source.change_id.is_some());
        match (source.kind.as_str(), &source.message_id) {
            _ if source.uri.is_some() => {
                return Err(Failure::invalid(
                    "Supply only the source fields for the selected kind",
                )
                .into());
            }
            ("workspace_file", None) if path && !change => {}
            ("vasco_spec", None) if path || change => {}
            ("session_message", Some(id)) if !path && !change => {
                ensure!(
                    !id.trim().is_empty() && id.len() <= 512 && !id.chars().any(char::is_control),
                    Failure::invalid("Invalid message ID")
                );
            }
            _ => {
                return Err(Failure::invalid(
                    "Supply only the source fields for the selected kind",
                )
                .into());
            }
        }
        if source.kind == "workspace_file" {
            let path = source.path.as_deref().context("missing path")?;
            ensure!(
                path.len() <= 1024
                    && !path.trim().is_empty()
                    && !path.contains(['\\', ':'])
                    && !path.chars().any(char::is_control)
                    && path.split('/').all(|p| !matches!(p, "" | "." | "..")),
                "invalid path"
            );
        } else if source.kind == "vasco_spec" {
            if let Some(path) = &source.path {
                ensure!(
                    clean_path(path),
                    Failure::invalid("Expected a normalized workspace-relative path")
                );
            }
            if let Some(id) = &source.change_id {
                ensure!(
                    valid_change_id(id),
                    Failure::invalid("Invalid Vasco change ID")
                );
            }
            if let Some(path) = &source.path {
                ensure!(
                    path.ends_with(".md"),
                    Failure::invalid("Vasco pins must reference Markdown")
                );
                if let Some(dir) = change_dir(path) {
                    ensure!(
                        path == &format!("{dir}/spec.md"),
                        Failure::invalid("Vasco change pins must reference spec.md")
                    );
                    ensure!(
                        source
                            .change_id
                            .as_deref()
                            .is_none_or(|id| Some(id) == change_id(dir)),
                        Failure::invalid("Vasco path and change ID do not match")
                    );
                } else {
                    ensure!(
                        source.change_id.is_none(),
                        Failure::invalid("Vasco change ID does not match the path")
                    );
                }
            }
        }
        ensure!(
            self.update_doc_id.as_deref().is_none_or(|id| {
                id.strip_prefix("n-pin-").is_some_and(|tail| {
                    !tail.is_empty()
                        && tail.len() <= 64
                        && tail
                            .bytes()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                })
            }),
            Failure::invalid("Invalid pinned doc ID")
        );
        let label = |t: &str, max| {
            !t.trim().is_empty() && t.len() <= max && !t.chars().any(char::is_control)
        };
        ensure!(
            source.revision_label.as_ref().is_none_or(|t| label(t, 128)),
            Failure::invalid("revision_label must be short single-line text")
        );
        ensure!(
            self.title.as_ref().is_none_or(|t| label(t, 256)),
            Failure::invalid("title must be short single-line text")
        );
        ensure!(
            self.summary
                .as_ref()
                .is_none_or(|t| t.len() <= 2048 && !t.contains('\0')),
            Failure::invalid("summary must be at most 2048 UTF-8 bytes")
        );
        Ok(())
    }
}

fn resolve(id: &str, tree: Tree) -> Result<String> {
    ensure!(
        !tree.truncated,
        Failure("unavailable", "Incomplete directory listing")
    );
    let mut matched = tree
        .entries
        .into_iter()
        .filter(|e| e.directory)
        .map(|e| format!("specs/changes/{}", e.name))
        .filter(|dir| change_id(dir) == Some(id));
    let dir = matched.next().ok_or(Failure("not_found", MISSING))?;
    ensure!(
        matched.next().is_none(),
        Failure(
            "revision_conflict",
            "Multiple Vasco change directories use this ID"
        )
    );
    Ok(format!("{dir}/spec.md"))
}
impl Capture {
    pub fn path(&self) -> Option<&str> {
        self.doc.source.path.as_deref()
    }
    pub fn resolve_change(&mut self, tree: Tree) -> Result<()> {
        let id = self
            .doc
            .source
            .change_id
            .as_deref()
            .context("missing change")?;
        self.doc.source.path = Some(resolve(id, tree)?);
        self.doc.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_vasco_requests_as_main() -> Result<()> {
        // From 444e09200a, SourceInput::validate_shape(true) on each source.
        let cases: Vec<(Value, String)> =
            serde_json::from_str(include_str!("present/contract.json"))?;
        assert_eq!(cases.len(), 14);
        for (source, expected) in cases {
            let doc: Document = serde_json::from_value(json!({"source":source}))?;
            let answer = doc
                .validate()
                .err()
                .map_or_else(|| "ok".into(), |e| e.to_string());
            assert_eq!(answer, expected, "{source}");
        }
        Ok(())
    }
    #[test]
    fn resources_are_specifications_or_files() -> Result<()> {
        let dir = "specs/changes/chg-01abcd-add";
        for (uri, found) in [
            (
                dir.to_owned(),
                Some(("vasco_spec", format!("{dir}/spec.md"))),
            ),
            (
                format!("{dir}/spec.md"),
                Some(("vasco_spec", format!("{dir}/spec.md"))),
            ),
            (
                format!("{dir}/tasks.md"),
                Some(("workspace_file", format!("{dir}/tasks.md"))),
            ),
            (
                "docs/a.md".into(),
                Some(("workspace_file", "docs/a.md".into())),
            ),
            ("https://example.com/a".into(), None),
            ("../a.md".into(), None),
        ] {
            let mut doc: Document =
                serde_json::from_value(json!({"source":{"kind":"resource","uri":uri}}))?;
            let done = doc.locate().and_then(|()| doc.validate());
            assert_eq!(done.is_ok(), found.is_some(), "{uri}");
            if let Some((kind, path)) = found {
                assert_eq!((&*doc.source.kind, doc.source.path), (kind, Some(path)));
            }
        }
        Ok(())
    }
    #[test]
    fn only_one_complete_directory_match() -> Result<()> {
        let list = |names: &[&str], truncated| {
            serde_json::from_value::<Tree>(json!({"entries":names.iter().map(|n|json!({"name":n,"directory":true})).collect::<Vec<_>>(),"truncated":truncated})).unwrap()
        };
        let id = "chg-01abcd";
        let dir = "chg-01abcd-title";
        assert!(resolve(id, list(&[dir], true)).is_err());
        assert!(resolve(id, list(&[dir, "chg-01abcd-else"], false)).is_err());
        assert!(
            resolve(
                id,
                list(&["other-chg-01abcd-title", "chg-01abcd-../bad"], false)
            )
            .is_err()
        );
        assert_eq!(
            resolve(id, list(&[dir, "chg-01abce-other"], false))?,
            "specs/changes/chg-01abcd-title/spec.md"
        );
        Ok(())
    }
}
