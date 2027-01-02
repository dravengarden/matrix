//! Additional owner operations. The session and operation form the receipt key.
use super::{
    Ask, Door, Family, Mode,
    answer::{no, ok, refused},
    help::Topic,
    reads,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const DOCUMENTS: Family = Family {
    operations: &["documents.mutate"],
    receipts: Some("documents"),
    open: |d| d.sources.resources && d.sources.drafts && d.policy.mode != Mode::List,
    answer: |d, q| Box::pin(async move { document(&d, q) }),
};
const GUIDE: &str = "// documents.mutate: {document_id,expected_revision,change}. Use write_text to preserve attachments. A write requires attachments. Check matrix_receipt with domain documents and the same operation.\n";
pub const DOCUMENT_TOPIC: Topic = Topic {
    actions: |d| {
        if (DOCUMENTS.open)(d) {
            GUIDE.into()
        } else {
            String::new()
        }
    },
    value: |d| {
        let mut data = (reads::documents::TOPIC.value)(d);
        if (DOCUMENTS.open)(d) {
            data["types"] = json!(format!(
                "{}{GUIDE}",
                data["types"].as_str().unwrap_or_default()
            ));
        }
        data
    },
    ..reads::documents::TOPIC
};
fn key(d: &Door, q: &Ask) -> Option<String> {
    let op = if q.action == "receipts.get" {
        if q.operation.is_some() || q.arguments.as_object()?.len() != 2 {
            return None;
        }
        q.arguments["operation"].as_str()?
    } else {
        q.operation.as_deref()?
    };
    if op.trim().is_empty() || op.len() > 128 || op.chars().any(char::is_control) {
        return None;
    }
    Some(format!(
        "agent-{:x}",
        Sha256::digest(serde_json::to_vec(&(&d.binding.launch.session_id, op)).ok()?)
    ))
}
fn authorized(d: &Door, tx: &rusqlite::Transaction<'_>) -> anyhow::Result<bool> {
    Ok(
        reads::caller(tx, &d.binding)?.as_ref() == Some(&d.sources.owner)
            && !tx
                .prepare("SELECT 1 FROM automation_runs WHERE session=?")?
                .exists([&d.binding.launch.session_id])?,
    )
}
fn document(d: &Door, q: Ask) -> Value {
    let Some(key) = key(d, &q) else {
        return no("invalid_operation");
    };
    let receipt = q.action == "receipts.get";
    let view = |v: &Value| reads::documents::document_view(v, false);
    let result = d.root.agent_draft(
        &d.sources.owner,
        &key,
        (!receipt).then_some(q.arguments),
        |tx| authorized(d, tx),
    );
    let Ok((status, data)) = result else {
        return json!({"schema":1,"state":"error","error":{"code":"outcome_unknown"}});
    };
    match status.as_u16() {
        200 if receipt => ok(data),
        200 => ok(json!({"status":"committed","deleted":data["deleted"],"document":view(&data)})),
        403 => no("permission_denied"),
        409 => {
            json!({"schema":1,"state":"error","error":{"code":"revision_conflict"},"current":view(&data["current"])})
        }
        410 => no("purged"),
        507 => no("storage_full"),
        _ => refused(
            "invalid_mutation",
            data["error"].as_str().unwrap_or("Invalid draft change"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[test]
    fn drafts_are_scoped_replayable_and_revision_checked() -> anyhow::Result<()> {
        let (_dir, mut door) = super::super::sessions::tests::fixture_of("mine")?;
        let mut sources = reads::Sources::default();
        sources.drafts = true;
        door.sources = Arc::new(sources);
        assert!(!(DOCUMENTS.open)(&door));
        Arc::get_mut(&mut door.sources).unwrap().resources = true;
        let create = json!({"document_id":"test","expected_revision":0,"change":{"type":"create","title":"A","kind":"document","body":"private"}});
        let change = |d: &Door, id: &str, arguments: Value| {
            document(
                d,
                Ask {
                    action: "documents.mutate".into(),
                    operation: Some(id.into()),
                    arguments,
                },
            )
        };
        assert_eq!(
            change(&door, "a", create.clone())["error"]["code"],
            "permission_denied"
        );
        Arc::get_mut(&mut door.sources).unwrap().owner = "me".into();
        let res = change(&door, "a", create.clone());
        assert_eq!(res["value"]["document"]["revision"], 1, "{res}");
        assert!(!res.to_string().contains("private"));
        assert_eq!(res, change(&door, "a", create.clone()));
        assert_eq!(
            change(&door, "b", create)["error"]["code"],
            "revision_conflict"
        );
        let receipt = document(
            &door,
            Ask {
                action: "receipts.get".into(),
                operation: None,
                arguments: json!({"domain":"documents","operation":"a"}),
            },
        );
        assert_eq!(receipt["value"]["document_id"], "test");
        let mut edit = json!({"document_id":"test","expected_revision":1,"change":{"type":"write","body":"updated"}});
        assert_eq!(
            change(&door, "c", edit.clone())["error"]["code"],
            "invalid_mutation"
        );
        edit["change"]["type"] = json!("write_text");
        assert_eq!(change(&door, "d", edit)["value"]["document"]["revision"], 2);
        Ok(())
    }
}

mod plan;
pub const AUTOMATIONS: Family = Family {
    operations: &[
        "automations.check",
        "automations.stage",
        "automations.mark_seen",
        "automations.pause",
        "automations.run_now",
        "automations.report_outcome",
    ],
    receipts: Some("automations"),
    open: reads::automations::FAMILY.open,
    answer: |d, q| Box::pin(async move { automation(&d, q) }),
};
const ACTIONS: &str = "// automations.check({spec}), stage({agent_id,spec,prompt_text} or {agent_id,files}), pause({automation}), mark_seen({automation,run_id}), run_now({automation}). trigger: {kind:\"cron\",expr,timezone} (five fields, an IANA zone, five minutes apart or more), {kind:\"interval\",every} (5m or more) or {kind:\"manual\"}. agent.preset: a Codex preset, as in sessions.create. Only offline read-only Codex plans on this Machine. Stage waits for human approval. run_now starts only an approved, active plan, once a minute, and not beside another run of it. A run has no Matrix tools, so cowboy_read_scopes and preflight are refused and report_outcome answers automation_run_required; its outcome is the end of its turn.\n";
pub const AUTOMATION_TOPIC: Topic = Topic {
    actions: |_| ACTIONS.into(),
    value: |d| {
        let data = (reads::automations::TOPIC.value)(d);
        json!({"types":format!("{}{ACTIONS}",data["types"].as_str().unwrap_or_default())})
    },
    ..reads::automations::TOPIC
};
fn automation(d: &Door, q: Ask) -> Value {
    if !d
        .root
        .journal()
        .read_with(|tx| authorized(d, tx))
        .unwrap_or(false)
    {
        return no("permission_denied");
    }
    let args = &q.arguments;
    let cmd = match q.action.as_str() {
        "automations.check" | "automations.stage" => {
            let check = q.action == "automations.check";
            let value = match plan::parse(args, &d.machine, check) {
                Ok(value) => value,
                Err((code, said)) if check => {
                    return ok(json!({"valid":false,"diagnostics":[{"code":code,"message":said}]}));
                }
                Err((code, said)) => return super::answer::refused(&code, &said),
            };
            if check {
                return ok(json!({"valid":true,"diagnostics":[]}));
            }
            value
        }
        "automations.report_outcome" => return no("automation_run_required"),
        "automations.mark_seen" | "automations.pause" | "automations.run_now" => {
            let seen = q.action == "automations.mark_seen";
            if args
                .as_object()
                .is_none_or(|o| o.len() != if seen { 2 } else { 1 })
                || seen && !args["run_id"].is_string()
            {
                return no("invalid_argument");
            }
            if seen {
                json!({"id":args["automation"],"action":"seen","run":args["run_id"]})
            } else {
                let run = q.action == "automations.run_now";
                json!({"id":args["automation"],"action":if run { "run" } else { "pause" }})
            }
        }
        "receipts.get" => Value::Null,
        _ => return no("unknown_operation"),
    };
    let Some(key) = key(d, &q) else {
        return no("invalid_operation");
    };
    let Ok(cmd) = serde_json::from_value(cmd) else {
        return no("invalid_argument");
    };
    match d
        .root
        .agent_automation(&d.sources.owner, &d.machine, &key, cmd, |tx| {
            authorized(d, tx)
        }) {
        Ok(v) => ok(v),
        Err(e) => match e.to_string().as_str() {
            "operation conflict" => no("operation_conflict"),
            "not_found" => no("not_found"),
            "not_runnable" => no("not_runnable"),
            "manual_run_rate_limited" => no("manual_run_rate_limited"),
            _ => {
                json!({"schema":1,"state":"error","error":{"code":"automation_unavailable","message":"Check the automations receipt before retrying."}})
            }
        },
    }
}
pub mod layout;
