//! What a person set for all their sessions, under the same names as before.
use super::*;
use axum::http::StatusCode as Code;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    operation: String,
    expected_revision: u64,
    changes: serde_json::Map<String, Value>,
}

fn stored(tx: &Transaction<'_>, owner: &str) -> Result<(u64, String, Value)> {
    Ok(tx
        .query_row(
            "SELECT revision,request,body FROM service_cache_settings WHERE owner=?",
            [owner],
            |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)),
        )
        .optional()?
        .map(|(revision, request, body)| Ok((revision, request, serde_json::from_str(&body)?)))
        .transpose()
        .map_err(|e: serde_json::Error| e)?
        .unwrap_or_else(|| (0, String::new(), rules::defaults())))
}

pub(super) fn values(tx: &Transaction<'_>, owner: &str) -> Result<Value> {
    Ok(stored(tx, owner)?.2)
}

/// As the page shows them, for a session of the same person.
pub(crate) fn read(tx: &Transaction<'_>, owner: &str) -> Result<Value> {
    Ok(preferences(tx, owner, None)?.1)
}

pub(super) fn preferences(
    tx: &Transaction<'_>,
    owner: &str,
    edit: Option<Edit>,
) -> Result<(Code, Value)> {
    let (mut revision, saved, mut values) = stored(tx, owner)?;
    let view = |revision: u64, values: &Value| json!({"scope":"context_rollover","revision":revision,"values":values});
    if let Some(edit) = edit {
        let request = serde_json::to_string(&edit)?;
        if request != saved {
            let reused = !saved.is_empty()
                && serde_json::from_str::<Edit>(&saved)?.operation == edit.operation;
            if reused
                || edit.changes.is_empty()
                || crate::id("operation", &edit.operation).is_err()
                || !edit.changes.iter().all(|(k, v)| rules::valid(k, v))
            {
                return Ok((
                    Code::UNPROCESSABLE_ENTITY,
                    json!({"error":{"code":"invalid_preferences"}}),
                ));
            }
            if edit.expected_revision != revision {
                return Ok((Code::CONFLICT, json!({"current":view(revision,&values)})));
            }
            for (key, value) in edit.changes {
                values[key] = value;
            }
            revision += 1;
            tx.execute(
                "INSERT INTO service_cache_settings VALUES(?,?,?,?) ON CONFLICT(owner) DO UPDATE SET
                 revision=excluded.revision,request=excluded.request,body=excluded.body",
                (owner, revision, request, values.to_string()),
            )?;
        }
    }
    Ok((
        Code::OK,
        json!({"preferences":view(revision,&values),"providers":providers()}),
    ))
}

fn providers() -> Vec<Value> {
    [
        ("claude-code", "Claude Code"),
        ("codex", "Codex"),
        ("antigravity", "Antigravity"),
    ]
    .into_iter()
    .map(|(id, name)| {
        let usual = rules::usual_minutes(id);
        json!({"id":id,"name":name,"builtin_idle_minutes":usual,"recommended_idle_minutes":usual,
            "policy_restricted":false,"restriction":null,"keepalive_independent":false})
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_counts_once_and_never_over_another_device() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        install(&tx)?;
        let save = |operation: &str, revision: u64, changes: Value| {
            preferences(
                &tx,
                "one",
                Some(Edit {
                    operation: operation.into(),
                    expected_revision: revision,
                    changes: changes.as_object().cloned().unwrap_or_default(),
                }),
            )
        };
        assert_eq!(
            preferences(&tx, "one", None)?.1["preferences"]["values"],
            rules::defaults()
        );
        let owner = json!({"idle_minutes":{"antigravity":60,"codex":240}});
        let first = save("a", 0, owner.clone())?;
        assert_eq!(first.1["preferences"]["revision"], 1);
        assert_eq!(save("a", 0, owner)?, first);
        assert_eq!(
            save("a", 1, json!({"enabled":false}))?.0,
            Code::UNPROCESSABLE_ENTITY
        );
        assert_eq!(save("b", 0, json!({"enabled":false}))?.0, Code::CONFLICT);
        assert_eq!(
            save("b", 1, json!({"provider":1}))?.0,
            Code::UNPROCESSABLE_ENTITY
        );
        save("c", 1, json!({"enabled":false}))?;
        let now = values(&tx, "one")?;
        assert_eq!(
            (&now["enabled"], &now["idle_minutes"]["codex"]),
            (&json!(false), &json!(240))
        );
        assert_eq!(values(&tx, "two")?, rules::defaults());
        Ok(())
    }
}
