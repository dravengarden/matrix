use super::*;
use rusqlite::OptionalExtension;
pub(in crate::host::mcp) const FAMILY: Family = Family {
    operations: &["preferences.update"],
    receipts: Some("preferences"),
    open: |d| d.sources.layout_write && d.policy.mode != Mode::List,
    answer: |d, q| Box::pin(async move { answer(&d, q) }),
};
const GUIDE: &str = "// matrix_execute({action:'preferences.update',operation,arguments:{scope:'about',expected_revision,changes}}) edits layout only. Check matrix_receipt({domain:'preferences',operation}) with the same operation.\n";
pub(in crate::host::mcp) const TOPIC: Topic = Topic {
    actions: |d| {
        if (FAMILY.open)(d) {
            GUIDE.into()
        } else {
            String::new()
        }
    },
    value: |d| {
        let mut data = (reads::preferences::TOPIC.value)(d);
        if (FAMILY.open)(d) {
            data["types"] = json!(format!(
                "{}{GUIDE}",
                data["types"].as_str().unwrap_or_default()
            ));
        }
        data
    },
    ..reads::preferences::TOPIC
};

fn answer(d: &Door, q: Ask) -> Value {
    let Some(key) = key(d, &q) else {
        return no("invalid_operation");
    };
    let db = d.root.journal();
    let receipt = q.action == "receipts.get";
    let operation = format!("preferences/{key}");
    let caller = &d.binding.launch.session_id;
    let digest = format!("{:x}", Sha256::digest(q.arguments.to_string()));
    let run = |tx: &rusqlite::Transaction<'_>| -> anyhow::Result<Value> {
        if !authorized(d, tx)? {
            return Ok(no("permission_denied"));
        }
        let saved: Option<(String, String)> = tx
            .query_row(
                "SELECT digest,receipt FROM agent_operations WHERE caller=? AND operation=?",
                (caller, &operation),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((previous, body)) = saved {
            if !receipt && digest != previous {
                return Ok(no("operation_conflict"));
            }
            return Ok(ok(serde_json::from_str(&body)?));
        }
        if receipt {
            return Ok(ok(json!({"status":"unknown"})));
        }
        let (status, data) =
            crate::host::storage::layout::agent_edit(tx, &d.sources.owner, &key, &q.arguments)?;
        match status.as_u16() {
            200 => {
                let result = json!({"status":"committed","preferences":data["preferences"]});
                tx.execute("INSERT INTO agent_operations(caller,operation,digest,created_ms,receipt) VALUES(?,?,?,?,?)",(caller,&operation,&digest,crate::host::now(),result.to_string()))?;
                Ok(ok(result))
            }
            409 => Ok(
                json!({"schema":1,"state":"error","error":{"code":"revision_conflict","admission":"not_submitted"},"current":data["current"]}),
            ),
            _ => Ok(no("invalid_preferences")),
        }
    };
    let unknown = || json!({"schema":1,"state":"error","error":{"code":"outcome_unknown","admission":"unknown"}});
    if db.needs_review() {
        return unknown();
    }
    if receipt {
        db.read_with(run)
    } else {
        db.write_with(run)
    }
    .unwrap_or_else(|_| unknown())
}
#[cfg(test)]
mod tests {
    use super::super::super::dispatch;
    use super::*;
    #[tokio::test]
    async fn layout_mcp_is_opt_in_scoped_and_replayable() -> anyhow::Result<()> {
        let (_dir, mut d) = super::super::super::sessions::tests::fixture_of("mine")?;
        let edit = |op: &str, rev: u64, changes: Value| Ask {
            action: "preferences.update".into(),
            operation: Some(op.into()),
            arguments: json!({"scope":"about","expected_revision":rev,"changes":changes}),
        };
        let first = || edit("a", 0, json!({"usage_windows":["bound-x::auto::W::5h"]}));
        let receipt = || Ask {
            action: "receipts.get".into(),
            operation: None,
            arguments: json!({"domain":"preferences","operation":"a"}),
        };
        assert_eq!(
            dispatch(d.clone(), first()).await["error"]["code"],
            "capability_disabled"
        );
        let mut s = reads::Sources::default();
        s.layout_write = true;
        d.sources = std::sync::Arc::new(s);
        assert_eq!(
            dispatch(d.clone(), first()).await["error"]["code"],
            "permission_denied"
        );
        std::sync::Arc::get_mut(&mut d.sources).unwrap().owner = "me".into();
        for changes in [
            json!({"enabled":true}),
            json!({"usage_windows":["bad"]}),
            json!({"usage_order":["a","a"]}),
        ] {
            assert_eq!(
                dispatch(d.clone(), edit("a", 0, changes)).await["error"]["code"],
                "invalid_preferences"
            );
        }
        let saved = dispatch(d.clone(), first()).await;
        assert_eq!(saved["value"]["preferences"]["revision"], 1, "{saved}");
        let hide = || json!({"usage_top_bar_hidden":["bound-x"]});
        assert_eq!(
            dispatch(d.clone(), edit("a", 1, hide())).await["error"]["code"],
            "operation_conflict"
        );
        assert_eq!(
            dispatch(d.clone(), edit("b", 0, hide())).await["error"]["code"],
            "revision_conflict"
        );
        assert_eq!(
            dispatch(d.clone(), edit("c", 1, hide())).await["value"]["preferences"]["revision"],
            2
        );
        assert_eq!(dispatch(d.clone(), first()).await, saved);
        assert_eq!(dispatch(d.clone(), receipt()).await, saved);
        std::sync::Arc::get_mut(&mut d.sources).unwrap().owner = "other".into();
        assert_eq!(
            dispatch(d, receipt()).await["error"]["code"],
            "permission_denied"
        );
        Ok(())
    }
}
