use super::*;
use rusqlite::OptionalExtension;
pub const FAMILY: Family = Family {
    operations: &["preferences.update"],
    receipts: Some("preferences"),
    open: |d| d.sources.layout_write && d.policy.mode != Mode::List,
    answer: |d, q| Box::pin(async move { answer(&d, q) }),
};
const GUIDE: &str = "// matrix_execute({action:'preferences.update',operation,arguments:{scope:'about',expected_revision,changes}}) edits layout only. Check matrix_receipt({domain:'preferences',operation}) with the same operation.\n";
pub const TOPIC: Topic = Topic {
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
