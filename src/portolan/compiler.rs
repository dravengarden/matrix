//! Closed v1 candidate format. Parsed inputs are immutable and errors never
//! include attacker-controlled names, values or parser diagnostics.
pub mod files;
mod json;
pub mod p10;
pub use json::{canonical, parse as closed_json};
mod nfc;
use super::authority::{Decision, Effects, decide};
use super::registry::{Bucket, lookup};
use crate::store::preferences::{self, PreferenceChange};
use files::{Files, layout, split};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Error(pub u8);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "candidate gate {}: {}", self.0, self.hint())
    }
}
impl std::error::Error for Error {}
impl Error {
    // Source diagnostics can contain credentials, paths and untrusted key names.
    pub(super) fn redacted<T>(self) -> impl FnOnce(T) -> Self {
        move |cause| {
            tracing::debug!(
                gate = self.0,
                reason = std::any::type_name_of_val(&cause),
                "candidate refused"
            );
            self
        }
    }
    pub fn hint(self) -> &'static str {
        match self.0 {
            1 => "Use a registered directory and its exact sibling files",
            2 => "Reduce candidate or sidecar size",
            3 => "Use UTF-8 NFC with LF and no control characters",
            4 => "Use unique JSON keys and safe integers",
            5 => "Use only the versioned metadata fields for this identity",
            6 => "Move frontmatter to the sibling JSON file",
            7 => "Remove secrets and resolve placeholders",
            8 => "Select visible, acyclic references and enabled writers",
            9 => "Check ownership, revisions, policy and effective limits",
            _ => "Replan against the current base and policy",
        }
    }
}
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
pub struct Resource {
    pub document: Value,
    pub sibling: Option<String>,
}
#[derive(Debug)]
pub struct Candidate(pub(super) BTreeMap<String, Resource>);
fn sha(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn sensitive(s: &str) -> bool {
    static PATTERN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)(-----BEGIN [A-Z ]*PRIVATE KEY|\$\{|\{\{|<placeholder>|change[_-]?me|bearer\s+\S+|sk-[A-Za-z0-9_-]{8,}|gh[pousr]_|github_pat_|AKIA[A-Z0-9]{16}|(?:password|secret|api[_-]?key|token)\s*[:=]|://[^/\s]+:[^/\s]+@)").unwrap()
    });
    PATTERN.is_match(s)
}
fn lint(v: &Value) -> bool {
    match v {
        Value::String(s) => sensitive(s),
        Value::Object(m) => m.iter().any(|(k, v)| sensitive(k) || lint(v)),
        Value::Array(a) => a.iter().any(lint),
        _ => false,
    }
}
fn schema(kind: &str, id: &str, v: &Value) -> Result<()> {
    let m = v.as_object().ok_or(Error(5))?;
    static SCHEMA: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("compiler/v1.json")).unwrap()
    });
    let properties = &SCHEMA["properties"];
    if v["version"] != properties["version"]["const"]
        || v["kind"] != kind
        || v["id"] != id
        || !properties["kind"]["enum"]
            .as_array()
            .unwrap()
            .contains(&v["kind"])
        || m.keys().any(|k| properties.get(k).is_none())
        || SCHEMA["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| !m.contains_key(k.as_str().unwrap()))
    {
        return Err(Error(5));
    }
    if let Some(deps) = m.get("dependencies")
        && !deps
            .as_array()
            .is_some_and(|a| a.iter().all(Value::is_string))
    {
        return Err(Error(5));
    }
    let fields = v["fields"]
        .as_object()
        .filter(|f| !f.is_empty())
        .ok_or(Error(5))?;
    let allowed = match kind {
        "skills" | "automations" | "overlays" => {
            fields.len() == 1
                && v["fields"]["description"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && s.len() <= 1024)
        }
        "resources" => {
            fields.len() == 3
                && v["fields"]["revision"].as_i64().is_some_and(|n| n > 0)
                && v["fields"]["archived"].is_boolean()
                && serde_json::from_value::<crate::store::policy_profiles::registry::Resource>(
                    v["fields"]["definition"].clone(),
                )
                .is_ok()
        }
        "agents" if fields.get("delete") == Some(&Value::Bool(true)) => fields.len() == 1,
        "agents" => fields.iter().all(|(k, v)| match k.as_str() {
            "name" => v.is_string(),
            "model" | "effort" => v.is_string() || v.is_null(),
            "concurrency" => v.as_u64().is_some_and(|n| n > 0),
            "bindings" => {
                serde_json::from_value::<Vec<crate::store::policy_profiles::pins::Bound>>(v.clone())
                    .is_ok_and(|pins| !pins.is_empty())
            }
            "tools" | "skills" | "mcp_bindings" => {
                v.as_array().is_some_and(|a| a.iter().all(Value::is_string))
            }
            _ => false,
        }),
        "routes" => {
            fields.keys().all(|k| {
                k == "agent_ids" || k == "overlay" || k == "pin_heads" && fields[k] == true
            }) && v["fields"]["agent_ids"]
                .as_array()
                .is_some_and(|a| !a.is_empty() && a.iter().all(Value::is_string))
        }
        "notifications" => fields.iter().all(|(k, v)| {
            matches!(k.as_str(), "completed" | "failed" | "needs_attention") && v.is_boolean()
        }),
        "preferences" => {
            let scope = id.replace('-', "_");
            fields
                .keys()
                .all(|k| lookup(&format!("{scope}.{k}")).is_some_and(|s| s.bucket == Bucket::B))
                && preferences::valid(&PreferenceChange {
                    scope,
                    expected_revision: 0,
                    changes: v["fields"].clone(),
                })
        }
        "defaults" => fields.iter().all(|(k, v)| match k.as_str() {
            "turn_budget" => v.is_null() || v.as_u64().is_some_and(|n| (1..=256).contains(&n)),
            "review_effort" => {
                v.is_null()
                    || v.as_object().is_some_and(|m| {
                        !m.is_empty()
                            && m.iter().all(|(k, v)| {
                                matches!(k.as_str(), "gpt_effort" | "claude_effort")
                                    && matches!(v.as_str(), Some("standard" | "max"))
                            })
                    })
            }
            "agent_tools" => {
                v.is_null()
                    || v.as_object().is_some_and(|m| {
                        !m.is_empty()
                            && m.iter().all(|(k, v)| match k.as_str() {
                                "enabled" | "memory_tools" | "memory_recall" | "images"
                                | "self_images" => v.is_boolean(),
                                "max_concurrent" => v.is_u64(),
                                _ => false,
                            })
                    })
            }
            _ => false,
        }),
        "placement-profiles" | "call-policies" | "environment-profiles" => {
            p10::validate_fields(kind, &v["fields"])
        }
        "project-environments" => {
            !m.contains_key("dependencies") && p10::validate_fields(kind, &v["fields"])
        }
        _ => false,
    };
    if allowed { Ok(()) } else { Err(Error(5)) }
}
pub fn validate(files: &Files) -> Result<Candidate> {
    let mut ids = BTreeSet::new();
    for path in files.keys() {
        let (kind, id, name) = split(path)?;
        let (metadata, md) = layout(kind).ok_or(Error(1))?;
        let key = format!("{kind}/{id}");
        if (name != metadata && Some(name) != md)
            || !files.contains_key(&format!("{key}/{metadata}"))
            || md.is_some_and(|n| !files.contains_key(&format!("{key}/{n}")))
        {
            return Err(Error(1));
        }
        ids.insert((kind, id));
    }
    let mut remaining = files::MAX;
    for (path, bytes) in files {
        if bytes.len() > files::limit(split(path)?.2).min(remaining) {
            return Err(Error(2));
        }
        remaining -= bytes.len();
    }
    for bytes in files.values() {
        if !nfc::valid(std::str::from_utf8(bytes).map_err(Error(3).redacted())?) {
            return Err(Error(3));
        }
    }
    let mut resources = BTreeMap::new();
    for (kind, id) in ids {
        let (metadata, md) = layout(kind).unwrap();
        let key = format!("{kind}/{id}");
        let document = json::parse(&files[&format!("{key}/{metadata}")])?;
        let sibling =
            md.map(|name| String::from_utf8(files[&format!("{key}/{name}")].clone()).unwrap());
        resources.insert(key, Resource { document, sibling });
    }
    for (key, r) in &resources {
        let (kind, id) = key.split_once('/').unwrap();
        schema(kind, id, &r.document)?;
    }
    if resources.values().any(|r| {
        r.sibling
            .as_ref()
            .is_some_and(|s| s.trim_start().starts_with("---"))
    }) {
        return Err(Error(6));
    }
    if resources
        .values()
        .any(|r| lint(&r.document) || r.sibling.as_deref().is_some_and(sensitive))
    {
        return Err(Error(7));
    }
    Ok(Candidate(resources))
}
impl Candidate {
    pub fn runtime_skill(&self, id: &str) -> Option<String> {
        let r = self.0.get(&format!("skills/{id}"))?;
        Some(format!(
            "---\nname: {}\ndescription: {}\n---\n{}",
            json!(id),
            r.document["fields"]["description"],
            r.sibling.as_ref()?
        ))
    }
    pub fn revision(&self, key: &str) -> Option<String> {
        let r = self.0.get(key)?;
        Some(sha(json::canonical(&json!([
            r.document,
            r.sibling.as_ref().map(sha)
        ]))))
    }
}
/// Resolved by the enforcing owner against this exact candidate revision.
/// Callers cannot supply effects in a document.
#[derive(Debug, serde::Serialize)]
pub struct Resolution {
    pub revision: String,
    pub before: Effects,
    pub after: Effects,
    pub bounds: Option<[Effects; 3]>,
    // Concrete admission receipts cover host/catalog, enabled named
    // account and owner definition separately. They authorize no expansion.
    pub(crate) admissions: BTreeSet<String>,
}
impl Resolution {
    #[must_use]
    pub fn without_admissions(
        revision: String,
        before: Effects,
        after: Effects,
        bounds: Option<[Effects; 3]>,
    ) -> Self {
        Self {
            revision,
            before,
            after,
            bounds,
            admissions: BTreeSet::new(),
        }
    }
}
#[derive(Default)]
pub struct Context {
    pub agent_defaults: BTreeMap<String, crate::store::reader_floor::AgentRevision>,
    pub incomparable: BTreeSet<String>,
    pub owner: String,
    pub base: u64,
    pub policy: BTreeMap<String, u64>,
    pub current: BTreeMap<String, String>,
    pub originals: BTreeMap<String, Value>,
    pub writable: BTreeSet<String>,
    pub human: bool,
    pub resolved: BTreeMap<String, Resolution>,
}
#[derive(Debug, PartialEq)]
pub struct Plan {
    pub digest: String,
    pub impact: BTreeMap<String, Value>,
    pub requires_step_up: bool,
}
fn resolve(candidate: &Candidate, c: &Context) -> Result<()> {
    let mut resolved = BTreeSet::new();
    while resolved.len() < candidate.0.len() {
        let count = resolved.len();
        for (key, r) in &candidate.0 {
            let kind = r.document["kind"].as_str().unwrap();
            if matches!(kind, "skills" | "automations" | "overlays") {
                return Err(Error(8));
            }
            if c.current.get(key) == candidate.revision(key).as_ref() {
                resolved.insert(key.as_str());
                continue;
            }
            let mut deps = BTreeSet::new();
            for dep in r.document["dependencies"].as_array().into_iter().flatten() {
                let name = dep.as_str().ok_or(Error(8))?;
                if !deps.insert(name)
                    || !name
                        .split_once('/')
                        .is_some_and(|(k, id)| layout(k).is_some() && files::slug(id))
                {
                    return Err(Error(8));
                }
            }
            if kind == "routes" {
                for id in r.document["fields"]["agent_ids"].as_array().unwrap() {
                    if !deps.contains(format!("agents/{}", id.as_str().unwrap()).as_str()) {
                        return Err(Error(8));
                    }
                }
            }
            if deps.iter().all(|d| {
                if candidate.0.contains_key(*d) {
                    resolved.contains(*d)
                } else {
                    c.current.contains_key(*d)
                }
            }) {
                resolved.insert(key.as_str());
            }
        }
        if count == resolved.len() {
            return Err(Error(8));
        }
    }
    Ok(())
}
fn authority(key: &str, resource: &Resource, c: &Context, revision: &str) -> Result<bool> {
    let (kind, id) = key.split_once('/').ok_or(Error(9))?;
    let resolved = c.resolved.get(key).filter(|r| r.revision == revision);
    let effects = resolved.and_then(|r| {
        r.bounds
            .as_ref()
            .map(|bounds| (&r.before, &r.after, bounds.each_ref()))
    });
    let mut step_up = c.incomparable.contains(key);
    for k in resource.document["fields"].as_object().unwrap().keys() {
        let path = match kind {
            "preferences" => format!("{}.{k}", id.replace('-', "_")),
            "notifications" => format!("automation_notification_prefs.{k}"),
            "defaults" => match k.as_str() {
                "agent_tools" => "agent_tools:",
                "turn_budget" => "agent_turn_budget:",
                "review_effort" => "agent_review_effort:",
                _ => return Err(Error(9)),
            }
            .into(),
            _ => format!("{kind}.{k}"),
        };
        let surface = lookup(&path).ok_or(Error(9))?;
        if matches!(kind, "agents" | "routes") {
            let r = resolved.ok_or(Error(9))?;
            if !c.writable.contains(key)
                || surface.bucket != Bucket::B
                || surface.authority != super::registry::Authority::Bounded
                || !r.after.within(&r.before)
                || r.admissions.is_empty()
                || !c.policy.contains_key("registry")
                || !c.policy.contains_key(key)
                || !r
                    .admissions
                    .iter()
                    .all(|admission| c.policy.contains_key(admission))
            {
                return Err(Error(9));
            }
            continue;
        }
        match decide(surface, c.writable.contains(key), effects) {
            Decision::Deny => return Err(Error(9)),
            Decision::RequireHumanStepUp => step_up = true,
            Decision::Allowed => {}
        }
    }
    Ok(step_up)
}
fn semantic(key: &str, r: &Resource, c: &Context) -> Result<Option<Value>> {
    let previous = c.originals.get(key);
    let fields = &r.document["fields"];
    let delete = fields["delete"] == true;
    let affected = c
        .originals
        .iter()
        .filter(|(_, doc)| {
            doc["dependencies"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == key))
        })
        .map(|(k, _)| k)
        .collect::<Vec<_>>();
    if delete && (previous.is_none() || !affected.is_empty() || !c.human)
        || fields["pin_heads"] == true && !c.human
    {
        return Err(Error(9));
    }
    let mut merged = previous
        .map(|p| p["fields"].clone())
        .unwrap_or_else(|| json!({}));
    let mut changes = BTreeMap::new();
    for (name, next) in fields.as_object().unwrap() {
        let before = merged.get(name).cloned();
        let mut after = next.clone();
        if key.starts_with("defaults/")
            && let Some(patch) = next.as_object()
            && let Some(Value::Object(mut old)) = before.clone()
        {
            old.extend(patch.clone());
            after = Value::Object(old);
        }
        if before.as_ref() != Some(&after) {
            changes.insert(name.clone(), json!({"before":before,"after":after}));
            merged[name] = after;
        }
    }
    // This document is complete: leaving a field out puts its default back.
    if key.starts_with("project-environments/")
        && let Some(previous) = merged.as_object_mut()
    {
        let given = fields.as_object().unwrap();
        previous.retain(|name, before| {
            given.contains_key(name) || {
                changes.insert(name.clone(), json!({"before":before,"after":null}));
                false
            }
        });
    }
    if changes.is_empty() && r.sibling.is_none() {
        return Ok(None);
    }
    let action = if delete {
        "delete"
    } else if previous.is_some() {
        "edit"
    } else {
        "add"
    };
    Ok(Some(
        json!({"action":action,"changes":changes,"affected":affected,"dependencies":r.document["dependencies"],
        "effective_revision":if delete{None}else{Some(sha(json::canonical(&merged)))}, "effects":c.resolved.get(key)}),
    ))
}
pub fn plan(files: &Files, c: &Context) -> Result<Plan> {
    let candidate = validate(files)?;
    resolve(&candidate, c)?;
    let mut impact = BTreeMap::new();
    let mut requires_step_up = false;
    let mut revisions = BTreeMap::new();
    if c.owner.is_empty() {
        return Err(Error(9));
    }
    for (key, r) in &candidate.0 {
        let revision = candidate.revision(key).unwrap();
        revisions.insert(key, revision.clone());
        if c.current.get(key) == Some(&revision) {
            continue;
        }
        let scope = r.document["id"].as_str().unwrap().replace('-', "_");
        if key.starts_with("preferences/") && preferences::person_only_scope(&scope) && !c.human {
            return Err(Error(9));
        }
        requires_step_up |= authority(key, r, c, &revision)?;
        if let Some(diff) = semantic(key, r, c)? {
            impact.insert(key.clone(), diff);
        }
    }
    let digest = sha(json::canonical(&json!([
        c.owner,
        c.base,
        c.policy,
        c.current,
        revisions,
        c.resolved,
        impact,
        requires_step_up
    ])));
    Ok(Plan {
        digest,
        impact,
        requires_step_up,
    })
}
pub fn recheck(files: &Files, c: &Context, approved: &str) -> Result<Plan> {
    let p = plan(files, c)?;
    if p.digest != approved {
        return Err(Error(10));
    }
    Ok(p)
}
#[cfg(test)]
mod tests;
