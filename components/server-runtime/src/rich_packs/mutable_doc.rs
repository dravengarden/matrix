//! MutableDoc revisions are immutable canonical widget objects. The owning
//! actor's K1 expected revision serializes competing publications.
mod shape;

use std::fmt;

use crate::actor_ledger::{LocalCas, ObjectRef};
use crate::actor_runtime::ActorSnapshot;
use crate::widgets::{self, DOCUMENT_BYTES};
use serde_json::{Value, json};

#[derive(Debug)]
pub enum MutableDocError {
    AppRetired,
    TooLarge,
    Invalid,
    InvalidRevision,
    Json(serde_json::Error),
    Storage(anyhow::Error),
}

impl fmt::Display for MutableDocError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AppRetired => "app_retired",
            Self::TooLarge => "widget_too_large",
            Self::Invalid => "invalid_widget",
            Self::InvalidRevision => "invalid_revision",
            Self::Json(error) => return write!(f, "invalid widget JSON: {error}"),
            Self::Storage(error) => return write!(f, "widget publication failed: {error}"),
        })
    }
}

impl std::error::Error for MutableDocError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            Self::Storage(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}
type Result<T> = std::result::Result<T, MutableDocError>;

fn parse(raw: &[u8]) -> Result<Value> {
    if raw.len() > DOCUMENT_BYTES {
        return Err(MutableDocError::TooLarge);
    }
    serde_json::from_slice(raw).map_err(MutableDocError::Json)
}

// Check before conversion, including flat elements unreachable from the root.
fn retired(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(retired),
        Value::Object(map) => map.iter().any(|(key, v)| {
            (matches!(key.trim().to_ascii_lowercase().as_str(), "kind" | "type")
                && v.as_str().is_some_and(|s| {
                    matches!(
                        s.trim().to_ascii_lowercase().as_str(),
                        "app" | "dom_app" | "mcp_app" | "html_app"
                    )
                }))
                || retired(v)
        }),
        _ => false,
    }
}

fn validation_error(error: widgets::Invalid) -> MutableDocError {
    match error.message.as_str() {
        "executable widgets are retired" => MutableDocError::AppRetired,
        "larger than 24 KiB" | "json-render input larger than 24 KiB" => MutableDocError::TooLarge,
        _ => MutableDocError::Invalid,
    }
}

fn canonical(mut document: Value) -> Result<Value> {
    if retired(&document) {
        return Err(MutableDocError::AppRetired);
    }
    match document.get("schema").and_then(Value::as_str) {
        Some("1" | "/1") => document["schema"] = Value::from(widgets::SCHEMA),
        Some("/json-render/1") => {
            document["schema"] = Value::from(widgets::SCHEMA.replace("/1", "/json-render/1"));
        }
        _ => {}
    }
    let mut tree = widgets::prepare_input(&document).map_err(validation_error)?;
    if !shape::document(&tree) {
        return Err(MutableDocError::Invalid);
    }
    tree.sort_all_objects();
    Ok(tree)
}

pub struct MutableDoc {
    pub revision: i64,
    pub object: ObjectRef,
    size_bytes: usize,
}

impl MutableDoc {
    /// Use the committed base revision (zero for creation). Keep this pin
    /// through the transition that checks and advances that same base.
    pub fn publish_revision(cas: &LocalCas, base: i64, raw: &[u8]) -> Result<Self> {
        Self::stage(cas, base, canonical(parse(raw)?)?)
    }

    fn stage(cas: &LocalCas, base: i64, tree: Value) -> Result<Self> {
        let revision = base
            .checked_add(1)
            .filter(|n| *n > 0)
            .ok_or(MutableDocError::InvalidRevision)?;
        let bytes = serde_json::to_vec(&tree).map_err(MutableDocError::Json)?;
        if bytes.len() > DOCUMENT_BYTES {
            return Err(MutableDocError::TooLarge);
        }
        let object = cas.stage(&bytes).map_err(MutableDocError::Storage)?;
        Ok(Self {
            revision,
            object,
            size_bytes: bytes.len(),
        })
    }

    /// ProposalExecutor input for a dedicated document actor. K1 checks
    /// the committed version again and re-pins the exact staged object.
    pub fn proposal(&self, snapshot: &ActorSnapshot, op_id: &str) -> Result<Value> {
        if snapshot.version.checked_add(1) != Some(self.revision) {
            return Err(MutableDocError::InvalidRevision);
        }
        Ok(json!({
            "actorId":snapshot.actor_id, "opId":op_id, "expectedVersion":snapshot.version,
            "state":{"revision":self.revision, "sha256":self.object.digest()},
            "objects":[{"sha256":self.object.digest(), "sizeBytes":self.size_bytes,"contentType":"application/json"}],
            "events":[], "messages":[], "effects":[], "wakes":[], "reservations":[], "resources":[]
        }))
    }

    pub fn read(&self, cas: &LocalCas) -> Result<Value> {
        let bytes = cas
            .read(self.object.digest())
            .map_err(MutableDocError::Storage)?;
        canonical(parse(&bytes)?)
    }

    pub fn patch(&self, cas: &LocalCas, raw_ops: &[u8]) -> Result<Self> {
        let ops = parse(raw_ops)?;
        if retired(&ops) {
            return Err(MutableDocError::AppRetired);
        }
        let next = widgets::apply_patch(
            &self.read(cas)?,
            ops.as_array().ok_or(MutableDocError::Invalid)?,
        )
        .map_err(validation_error)?;
        Self::stage(cas, self.revision, canonical(next)?)
    }
}
