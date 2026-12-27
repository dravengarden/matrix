//! Value transformations for a single checked session snapshot. The caller
//! supplies the anchor, revisions and binding from the same observation.
#![allow(dead_code, reason = "awaiting the joined state transaction")]

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result, ensure};
use serde_json::Value;

use super::{
    ACTIVE_SPEC, AGENTS, COLUMNS, COMPLETIONS, COPIED, Details, FROZEN, OBSERVED, POLICY, Row,
    SEGMENTS, SETTINGS, TABLES, Table,
};
use crate::session_binding::Binding;

mod metadata;
#[cfg(test)]
mod tests;

type Fields = BTreeMap<&'static str, Value>;

#[derive(Clone, PartialEq, Eq)]
struct Identity {
    session: String,
    incarnation: i64,
    owner: String,
}

#[derive(Clone, PartialEq)]
struct Payload {
    details: Details,
    revision: u64,
    retained: metadata::Retained,
    // Opaque references travel with the corresponding image. No CAS access here.
    references: Vec<String>,
}

// The Store supplies its current policy verifier. It owns the policy types
// and already depends on details. There is no default verifier.
struct Scope {
    owner: String,
    session: String,
    incarnation: i64,
    placement: String,
    agent_no: i32,
    agent: String,
    revision: i64,
}

enum PolicyEvidence<'a> {
    Bound {
        digest: &'a str,
        snapshot: &'a str,
    },
    Pending {
        inputs: &'a str,
        bound_digest: Option<&'a str>,
    },
}

type Verify = fn(Scope, PolicyEvidence<'_>) -> Result<()>;

struct Projection<'a> {
    verify: Verify,
    identity: &'a Identity,
    binding: &'a Binding,
    preferences: &'a Value,
}

fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value
        .as_str()
        .filter(|v| !v.is_empty())
        .with_context(|| format!("invalid {field}"))
}

fn number(row: &Row, field: &str) -> Result<i64> {
    row.get(field)
        .and_then(Value::as_i64)
        .with_context(|| format!("invalid {field}"))
}

fn required<'a>(row: &'a Row, field: &str) -> Result<&'a str> {
    text(row.get(field).context("incomplete row")?, field)
}

fn scope(details: &Details, id: &Identity, row: &Row, agent_no: i64) -> Result<Scope> {
    Ok(Scope {
        owner: id.owner.clone(),
        session: id.session.clone(),
        incarnation: id.incarnation,
        placement: text(&details.frozen["machine_id"], "machine_id")?.into(),
        agent_no: agent_no.try_into()?,
        agent: required(row, "agent_id")?.into(),
        revision: number(row, "agent_revision")?,
    })
}

fn validate_policy(details: &Details, id: &Identity, active: &Row, verify: Verify) -> Result<()> {
    let schema = &details.columns["required_policy_schema"];
    let intent = details.rows_of(POLICY).first();
    if schema.is_null() {
        ensure!(intent.is_none(), "unexpected policy intent");
    } else {
        ensure!(schema.as_i64() == Some(1), "unsupported policy schema");
    }
    for row in details.rows_of(AGENTS) {
        let digest = &row["policy_digest"];
        let snapshot = &row["policy_snapshot"];
        if digest.is_null() && snapshot.is_null() {
            ensure!(
                row != active || schema.is_null() || intent.is_some(),
                "missing policy"
            );
            continue;
        }
        let target = scope(details, id, row, number(row, "agent_no")?)?;
        verify(
            target,
            PolicyEvidence::Bound {
                digest: text(digest, "policy_digest")?,
                snapshot: text(snapshot, "policy_snapshot")?,
            },
        )?;
    }
    if let Some(row) = intent {
        ensure!(
            row["owner_user_id"] == id.owner && row["required_policy_schema"] == *schema,
            "policy scope mismatch"
        );
        let target = scope(details, id, row, 1)?;
        ensure!(number(active, "agent_no")? == 1, "wrong intent target");
        for field in ["agent_id", "agent_revision"] {
            ensure!(
                active[field].is_null() || active[field] == row[field],
                "intent mismatch"
            );
        }
        verify(
            target,
            PolicyEvidence::Pending {
                inputs: required(row, "inputs")?,
                bound_digest: active["policy_digest"].as_str(),
            },
        )?;
    }
    Ok(())
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key<'a> {
    Single,
    Sequence(i64),
    Completion(i64, &'a str),
}

fn key(table: Table, row: &Row) -> Result<Key<'_>> {
    match table.key {
        [] => Ok(Key::Single),
        [name] => {
            let n = number(row, name)?;
            ensure!(n >= 0, "negative row key");
            Ok(Key::Sequence(n))
        }
        [generation, message] if table == COMPLETIONS => {
            let n = number(row, generation)?;
            ensure!(
                n >= 0 && number(row, "before_seq")? >= 0,
                "invalid turn boundary"
            );
            number(row, "created_at_ms")?;
            Ok(Key::Completion(n, required(row, message)?))
        }
        _ => anyhow::bail!("unknown row identity"),
    }
}

fn validate_rows(details: &Details, projected: bool) -> Result<()> {
    ensure!(details.rows.len() == TABLES.len(), "missing table group");
    for &table in TABLES {
        let mut previous = None;
        for row in details.rows_of(table) {
            let active =
                table == AGENTS && row.get("state").and_then(Value::as_str) == Some("active");
            for &field in table.key.iter().chain(table.columns) {
                let omitted = projected && active && COPIED.contains(&field);
                ensure!(
                    row.contains_key(field) != omitted,
                    "incorrect shape for {}.{field}",
                    table.name
                );
            }
            ensure!(!row.contains_key("session_id"), "unexpected row owner");
            let current = key(table, row)?;
            ensure!(
                previous.as_ref().is_none_or(|last| last < &current),
                "duplicate or unordered {}",
                table.name
            );
            previous = Some(current);
        }
    }
    for row in details.rows_of(ACTIVE_SPEC) {
        ensure!(row["active_spec_id"].is_string(), "invalid active spec");
        number(row, "updated_at_ms")?;
    }
    Ok(())
}

fn validate_agents(details: &Details, projection: &Projection<'_>) -> Result<usize> {
    let mut active = None;
    let mut agents = BTreeSet::new();
    for (index, row) in details.rows_of(AGENTS).iter().enumerate() {
        let n = number(row, "agent_no")?;
        ensure!(n > 0 && agents.insert(n), "invalid agent identity");
        number(row, "created_at_ms")?;
        match required(row, "state")? {
            "active" => {
                ensure!(
                    active.is_none() && n == projection.binding.agent_no,
                    "active agent mismatch"
                );
                active = Some(index);
            }
            "retired" => {
                required(row, "provider")?;
                for field in [
                    "provider_account_id",
                    "provider_version",
                    "provider_generation_digest",
                    "config_preferences",
                ] {
                    ensure!(row[field].is_string(), "incomplete retired agent");
                }
            }
            _ => anyhow::bail!("unknown agent state"),
        }
    }
    let index = active.context("missing active agent")?;
    let segments = details.rows_of(SEGMENTS);
    ensure!(
        number(segments.first().context("no segments")?, "start_seq")? == 0,
        "missing initial segment"
    );
    for row in segments {
        ensure!(
            agents.contains(&number(row, "agent_no")?),
            "segment target missing"
        );
    }
    validate_policy(
        details,
        projection.identity,
        &details.rows_of(AGENTS)[index],
        projection.verify,
    )?;
    Ok(index)
}

fn json_text(value: Option<&Value>) -> Value {
    value.map_or(Value::Null, |v| Value::String(v.to_string()))
}

impl Projection<'_> {
    fn validate(&self, payload: &Payload, projected: bool) -> Result<usize> {
        let d = &payload.details;
        for (group, names) in [
            (&d.frozen, FROZEN),
            (&d.columns, COLUMNS),
            (&d.observed, OBSERVED),
        ] {
            ensure!(
                group.len() == names.len() && names.iter().all(|key| group.contains_key(key)),
                "incomplete columns"
            );
        }
        let id = self.identity;
        let owner = match &d.frozen["owner_user_id"] {
            Value::Null => "local",
            value => text(value, "owner_user_id")?,
        };
        ensure!(
            owner == id.owner
                && text(&d.frozen["id"], "id")? == id.session
                && d.frozen["created_at_ms"].as_i64() == Some(id.incarnation),
            "wrong session scope"
        );
        text(&d.frozen["provider"], "provider")?;
        ensure!(
            d.frozen["provider_account_id"].is_string()
                && self.binding.release.version.is_some()
                && self.binding.release.digest.is_some(),
            "incomplete active binding"
        );
        payload.retained.validate(&d.settings)?;
        validate_rows(d, projected)?;
        validate_agents(d, self)
    }

    fn copied(&self, frozen: &Fields) -> Result<Fields> {
        let b = self.binding;
        let fields = BTreeMap::from([
            ("provider", frozen["provider"].clone()),
            ("provider_account_id", frozen["provider_account_id"].clone()),
            ("provider_version", Value::from(b.release.version.clone())),
            (
                "provider_generation_digest",
                Value::from(b.release.digest.clone()),
            ),
            ("provider_auth_generation", Value::from(b.auth_generation)),
            ("provider_behavior", json_text(b.release.behavior.as_ref())),
            ("config_preferences", json_text(Some(self.preferences))),
            ("execution_binding", json_text(b.execution.as_ref())),
            ("agent_session_id", Value::from(b.native_id.clone())),
        ]);
        ensure!(
            fields.len() == COPIED.len() && COPIED.iter().all(|key| fields.contains_key(key)),
            "incomplete active projection"
        );
        Ok(fields)
    }

    fn import(&self, mut payload: Payload) -> Result<Payload> {
        let index = self.validate(&payload, false)?;
        let row = agent_mut(&mut payload.details, index)?;
        for &name in COPIED {
            row.remove(name);
        }
        Ok(payload)
    }

    fn restore(&self, mut payload: Payload) -> Result<Payload> {
        let index = self.validate(&payload, true)?;
        let fields = self.copied(&payload.details.frozen)?;
        let row = agent_mut(&mut payload.details, index)?;
        for (name, value) in fields {
            row.insert(name.to_owned(), value);
        }
        Ok(payload)
    }
}

fn agent_mut(details: &mut Details, index: usize) -> Result<&mut Row> {
    let table = TABLES
        .iter()
        .position(|t| *t == AGENTS)
        .context("no agent table")?;
    Ok(&mut details.rows[table][index])
}

// Only manifest names and ordinal positions can appear in diagnostics.
fn differences(expected: &Payload, found: &Payload) -> Vec<String> {
    let mut result = Vec::new();
    let (a, b) = (&expected.details, &found.details);
    for (group, left, right, fields) in [
        ("frozen", &a.frozen, &b.frozen, FROZEN),
        ("columns", &a.columns, &b.columns, COLUMNS),
        ("observed", &a.observed, &b.observed, OBSERVED),
        ("retained", &a.settings, &b.settings, SETTINGS),
    ] {
        for &name in fields {
            if left.get(name) != right.get(name) {
                result.push(format!("{group}.{name}"));
            }
        }
        if left.keys().ne(right.keys()) {
            result.push(group.into());
        }
    }
    if a.rows.len() != b.rows.len() {
        result.push("tables".into());
    }
    for &table in TABLES {
        let (left, right) = (a.rows_of(table), b.rows_of(table));
        if left.len() != right.len() {
            result.push(table.name.into());
        }
        for (i, (l, r)) in left.iter().zip(right).enumerate() {
            if l == r {
                continue;
            }
            result.push(format!("{}[{i}]", table.name));
            for &field in table.columns.iter().chain(table.key) {
                if l.get(field) != r.get(field) {
                    result.push(format!("{}[{i}].{field}", table.name));
                }
            }
        }
    }
    if expected.revision != found.revision {
        result.push("revision".into());
    }
    if expected.retained != found.retained {
        result.push("retained revisions or defaults".into());
    }
    if expected.references != found.references {
        result.push("references".into());
    }
    result
}
