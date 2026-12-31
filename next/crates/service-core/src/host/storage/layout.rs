//! Cosmetic order only. Unknown entries remain dormant when a placement
//! disappears. These strings must never select a target for a command.
use crate::http::Caller;
use anyhow::Result;
use axum::{
    Extension, Json, Router,
    http::{StatusCode as Code, header},
    routing::get,
};
use ledger::Journal;
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Lists = BTreeMap<String, Vec<String>>;
pub(in crate::host) fn agent_edit(
    tx: &Transaction<'_>,
    owner: &str,
    operation: &str,
    args: &Value,
) -> Result<(Code, Value)> {
    let invalid = || (Code::UNPROCESSABLE_ENTITY, Value::Null);
    if args["scope"] != "about" || args.as_object().is_none_or(|v| v.len() != 3) {
        return Ok(invalid());
    }
    let (Some(expected_revision), Ok(changes)) = (
        args["expected_revision"].as_u64(),
        serde_json::from_value::<Lists>(args["changes"].clone()),
    ) else {
        return Ok(invalid());
    };
    // Keep the original preferences API bounds. Window keys now name a
    // placement identity, just like the page. Dormant choices may outlive it.
    let mut seen = BTreeSet::new();
    for (field, ids) in &changes {
        if ids.len() > 256 {
            return Ok(invalid());
        }
        for id in ids {
            if id.len() > 128
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.:".contains(&c))
            {
                return Ok(invalid());
            }
            if field == "usage_windows" {
                let mut parts = id.split("::");
                let identity = parts.next().unwrap_or_default();
                let meter = parts.next().unwrap_or_default();
                if !identity
                    .strip_prefix("bound-")
                    .is_some_and(|s| crate::id("account", s).is_ok() && !s.contains(':'))
                    || !seen.insert(identity)
                    || meter.is_empty()
                    || meter.contains(':')
                    || !matches!(
                        (parts.next(), parts.next(), parts.next()),
                        (Some("W"), Some("5h"), None) | (Some("5h"), Some("W"), None)
                    )
                {
                    return Ok(invalid());
                }
            }
        }
    }
    layout(
        tx,
        owner,
        Some(Edit {
            operation: operation.into(),
            expected_revision,
            changes,
        }),
    )
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    operation: String,
    expected_revision: u64,
    changes: Lists,
}

fn valid(edit: &Edit) -> bool {
    !edit.operation.is_empty()
        && edit.operation.len() <= 128
        && edit
            .operation
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !edit.changes.is_empty()
        && edit.changes.iter().all(|(k, v)| {
            matches!(
                k.as_str(),
                "machine_order" | "usage_order" | "usage_top_bar_hidden" | "usage_windows"
            ) && v.len() <= 512
                && v.iter().collect::<BTreeSet<_>>().len() == v.len()
                && v.iter()
                    .all(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        })
}

fn layout(tx: &Transaction<'_>, owner: &str, edit: Option<Edit>) -> Result<(Code, Value)> {
    let (mut revision, saved, data): (u64, String, String) = tx
        .query_row(
            "SELECT revision,request,body FROM service_about_layout WHERE owner=?",
            [owner],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
        .unwrap_or_else(|| (0, String::new(), "{}".into()));
    let mut values: Lists = serde_json::from_str(&data)?;
    let view =
        |revision, values: Lists| json!({"scope":"about","revision":revision,"values":values});
    if let Some(edit) = edit {
        let request = serde_json::to_string(&edit)?;
        if request != saved {
            if !valid(&edit)
                || (!saved.is_empty()
                    && serde_json::from_str::<Edit>(&saved)?.operation == edit.operation)
            {
                return Ok((
                    Code::UNPROCESSABLE_ENTITY,
                    json!({"error":{"code":"invalid_layout"}}),
                ));
            }
            if edit.expected_revision != revision {
                return Ok((Code::CONFLICT, json!({"current":view(revision,values)})));
            }
            values.extend(edit.changes);
            revision += 1;
            tx.execute("INSERT INTO service_about_layout(owner,revision,request,body) VALUES(?,?,?,?)
            ON CONFLICT(owner) DO UPDATE SET revision=excluded.revision,request=excluded.request,body=excluded.body",
            (owner,revision,request,serde_json::to_string(&values)?))?;
        }
    }
    Ok((Code::OK, json!({"preferences":view(revision,values)})))
}

pub(in crate::host) fn observed(tx: &Transaction<'_>, owner: &str) -> Result<Value> {
    Ok(layout(tx, owner, None)?.1)
}

async fn access(
    db: Journal,
    caller: Caller,
    edit: Option<Edit>,
) -> Result<impl axum::response::IntoResponse, Code> {
    let Caller::Person { subject } = caller else {
        return Err(Code::FORBIDDEN);
    };
    let (status, body) = tokio::task::spawn_blocking(move || {
        if edit.is_some() {
            db.write_with(|tx| layout(tx, &subject, edit))
        } else {
            db.read_with(|tx| layout(tx, &subject, None))
        }
    })
    .await
    .ok()
    .and_then(Result::ok)
    .ok_or(Code::SERVICE_UNAVAILABLE)?;
    Ok((status, [(header::CACHE_CONTROL, "no-store")], Json(body)))
}

pub(super) fn routes(db: Journal) -> Router {
    let reader = db.clone();
    Router::new().route(
        "/v1/settings/layout",
        get(move |Extension(caller): Extension<Caller>| access(reader, caller, None)).put(
            move |Extension(caller): Extension<Caller>, Json(edit): Json<Edit>| {
                access(db, caller, Some(edit))
            },
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cosmetic_edits_are_scoped_and_replay_only_the_same_change() -> Result<()> {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("ledger"), &root.path().join("witness"))?;
        crate::join::Joined::install_events(&db)?;
        let save = |operation: &str, key: &str, expected_revision| {
            db.write_with(|tx| {
                layout(
                    tx,
                    "one",
                    Some(Edit {
                        operation: operation.into(),
                        expected_revision,
                        changes: Lists::from([(key.into(), vec!["m".into()])]),
                    }),
                )
            })
        };
        let first = save("a", "machine_order", 0)?;
        assert_eq!(first.1["preferences"]["revision"], 1);
        assert_eq!(save("a", "machine_order", 0)?, first);
        assert_eq!(save("a", "usage_order", 0)?.0, Code::UNPROCESSABLE_ENTITY);
        assert_eq!(save("b", "usage_order", 0)?.0, Code::CONFLICT);
        assert_eq!(save("b", "provider", 1)?.0, Code::UNPROCESSABLE_ENTITY);
        assert_eq!(
            save("c", "usage_order", 1)?.1["preferences"]["values"]["machine_order"],
            json!(["m"])
        );
        assert_eq!(
            db.read_with(|tx| layout(tx, "two", None))?.1["preferences"]["revision"],
            0
        );
        Ok(())
    }
}
