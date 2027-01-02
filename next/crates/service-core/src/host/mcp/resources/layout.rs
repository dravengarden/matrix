use super::*;
use rusqlite::OptionalExtension;
pub const FAMILY: Family = Family {
    operations: &["preferences.update"],
    receipts: Some("preferences"),
    open: |d| d.sources.layout_write && d.policy.mode != Mode::List,
    answer: |d, q| Box::pin(async move { answer(&d, q) }),
};
const GUIDE: &str = "// matrix_execute({action:'preferences.update',operation,arguments:{scope:'about',expected_revision,changes}}) edits the layout.\n// Review folders: arguments {scope:'code',folder_id,expected:Override,change:{inherit:true}|Override}. Override = {} (inherit) | {directory:null|string};\n// null = Automatic, string = 'project' | 'workspace::<machine>::<workspace>' | 'session::<id>'. Copy expected exactly from the folder in preferences.get('code').\n// The Review folder of this session alone lives in the open page and cannot be set here. Check matrix_receipt({domain:'preferences',operation}) with the same operation.\n";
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
        if q.arguments["scope"] == "code" {
            let done = review_folder(d, tx, &key, &q.arguments)?;
            if done["state"] == "ok" {
                tx.execute("INSERT INTO agent_operations(caller,operation,digest,created_ms,receipt) VALUES(?,?,?,?,?)",(caller,&operation,&digest,crate::host::now(),done["value"].to_string()))?;
            }
            return Ok(done);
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
    let done = if receipt {
        db.read_with(run)
    } else {
        db.write_with(run)
    }
    .unwrap_or_else(|_| unknown());
    if !receipt && q.arguments["scope"] == "code" && done["state"] == "ok" {
        // Names no session: every open page reads its folders again.
        d.root.changed("");
    }
    done
}

/// A missing override inherits, null is Automatic.
fn directory(value: &Value) -> Option<Option<Option<String>>> {
    let map = value.as_object()?;
    match map.get("directory") {
        None if map.is_empty() => Some(None),
        Some(Value::Null) if map.len() == 1 => Some(Some(None)),
        Some(Value::String(path)) if map.len() == 1 && !path.is_empty() && path.len() <= 1024 => {
            Some(Some(Some(path.clone())))
        }
        _ => None,
    }
}

fn review_folder(
    d: &Door,
    tx: &rusqlite::Transaction<'_>,
    key: &str,
    args: &Value,
) -> anyhow::Result<Value> {
    if !d.sources.code {
        return Ok(no("capability_disabled"));
    }
    if super::super::calls::window::only_keys(args, &["scope", "folder_id", "expected", "change"])
        .is_err()
    {
        return Ok(no("invalid_argument"));
    }
    let Some(folder) = args["folder_id"].as_str() else {
        return Ok(refused(
            "capability_disabled",
            "The new Matrix keeps the Review folder of one session in the open page only. Give folder_id to change what a folder of preferences.get('code') gives its sessions.",
        ));
    };
    let change = if args["change"] == json!({"inherit":true}) {
        Some(None)
    } else {
        // An empty change is not one.
        directory(&args["change"]).filter(Option::is_some)
    };
    let (Some(expected), Some(change)) = (directory(&args["expected"]), change) else {
        return Ok(no("invalid_argument"));
    };
    let owner = &d.sources.owner;
    Ok(
        match d
            .root
            .review_folder(tx, owner, key, folder, &expected, change)
        {
            Ok(Ok(())) => ok(json!({"status":"committed","scope":"code","durable_receipt":true})),
            Ok(Err(current)) => {
                let current = current.map_or_else(|| json!({}), |v| json!({"directory":v}));
                json!({"schema":1,"state":"error","error":{"code":"revision_conflict","admission":"not_submitted"},"current":current})
            }
            Err(e) if e.to_string().contains("no longer exists") => no("not_found"),
            Err(e) if e.to_string().starts_with("not accepted") => no("invalid_argument"),
            Err(e) => return Err(e),
        },
    )
}
