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
    path: Option<String>,
    change_id: Option<String>,
    revision_label: Option<String>,
}

pub(crate) struct Capture {
    pub place: manage::Place,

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
            let doc: Document = serde_json::from_value(args).map_err(|_| {
                Failure::invalid(
                    "Use the docs.present source and presentation fields from help:docs",
                )
            })?;
            doc.validate()?;
            Ok(Prepared::Read(Box::new(Capture {
                place,
                binding: binding.clone(),
                operation,
                digest,
                doc,
            })))
        })
    }

    pub(crate) fn save_document(&self, c: Capture, text: String) -> Result<Value> {
        let s = &c.binding.launch.session_id;
        let path = c.doc.source.path.context("unresolved source")?;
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
                .unwrap_or_else(|| path.chars().take(256).collect());
            let doc = PinMeta {
                session: s.clone(),
                first: position,
                last: position,
                created: (self.now)(),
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

// The same source contract as pinned_docs/source and spec_review at 444e09200a.
#[derive(Debug)]
pub(crate) struct Failure(pub &'static str, pub &'static str);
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
    fn validate(&self) -> Result<()> {
        let source = &self.source;
        match source.kind.as_str() {
            "workspace_file" if source.path.is_some() && source.change_id.is_none() => {}
            "vasco_spec" if source.path.is_some() || source.change_id.is_some() => {}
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
        } else {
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
    let dir = matched.next().ok_or(Failure(
        "not_found",
        "Pinned doc, Session or source not found",
    ))?;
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
    pub(crate) fn path(&self) -> Option<&str> {
        self.doc.source.path.as_deref()
    }
    pub(crate) fn resolve_change(&mut self, tree: Tree) -> Result<()> {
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
