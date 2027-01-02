//! docs.present: a file of the session's checkout as a card in the conversation.
use super::{
    Ask, Door, Family,
    answer::{no, refused},
    help::Topic,
};
use crate::{
    host::mcp::Machines,
    join::{
        Joined,
        present::{Failure, NoRoom, Origin, Prepared},
    },
};
use anyhow::{Context, Result};
use serde_json::{Value, json};

pub(super) const FAMILY: Family = Family {
    operations: &["docs.present"],
    receipts: Some("docs"),
    open: |door| door.docs,
    answer: |door, ask| Box::pin(answer(door, ask)),
};

pub(super) const TOPIC: Topic = Topic {
    name: "docs",
    open: |d| (FAMILY.open)(d) || (super::reads::docs::FAMILY.open)(d),
    value: |d| {
        let mut text = String::new();
        if (super::reads::docs::FAMILY.open)(d) {
            text.push_str(super::reads::docs::SDK);
        }
        if (FAMILY.open)(d) {
            text.push_str(DOCS_ACTION);
        }
        let mut value = json!({"types":text});
        if (FAMILY.open)(d) {
            value["review_guidance"] = json!([GUIDANCE]);
        }
        value
    },
    actions: |d| {
        if !d.docs {
            String::new()
        } else {
            "// docs.present: help(\"docs\").\n".into()
        }
    },
    cards: &[],
};

// The old text without the card states and the digest that are missing here.
const DOCS_ACTION: &str = r#"// Present reviewable resources (workspace documents or Markdown plans) via docs.present instead of copying into standalone Drafts.
// matrix_execute({action:"docs.present",operation,arguments:{source:{kind:"resource"|"workspace_file"|"session_message"|"vasco_spec",uri?,path?,message_id?,change_id?,revision_label?},title?,summary?,request_feedback?:boolean,update_doc_id?}}).
// resource: workspace path or change spec directory (preferred); workspace_file: path; session_message: durable native message ID or "<session>:<first event position>".
// Every source is captured as an immutable snapshot with Open Review and Bilingual. update_doc_id presents a new version under the same document ID.
// Set request_feedback:true when waiting on human review/approval.
// Receipt: matrix_receipt({domain:"docs",operation}).
// Replay identical operation/input; a pending receipt never authorizes a second presentation. Read text with {offset,chars}.
"#;

const GUIDANCE: &str = r#"Present a Vasco change spec via docs.present({source:{kind:"resource",uri:"specs/changes/<change_dir>/spec.md"},request_feedback:true}); kind=vasco_spec accepts path or change_id. This Matrix verifies no spec digest: take the one for approval from vasco in the checkout."#;

async fn answer(door: Door, ask: Ask) -> Value {
    let Ask {
        action,
        arguments,
        operation,
    } = ask;
    let (op, args) = if action == "docs.present" {
        (operation, Some(arguments))
    } else if operation.is_none() && arguments.as_object().is_some_and(|a| a.len() == 2) {
        (arguments["operation"].as_str().map(str::to_owned), None)
    } else {
        return no("invalid_argument");
    };
    let Some(op) = op else {
        return no("invalid_operation");
    };
    present(door.root, door.peers, door.binding, op, args)
        .await
        .unwrap_or_else(|error| {
            if let Some(Failure(code,message))=error.downcast_ref(){
                return json!({"schema":1,"state":"error","error":{"code":code,"message":message}});
            }
            if error.is::<NoRoom>() {
                return refused(
                    "storage_full",
                    "Storage is almost full. Keep the file and try the same operation when there is room.",
                );
            }
            refused(
                "document_unavailable",
                "Check the operation and relative path of a readable text file. Check the docs receipt before trying again.",
            )
        })
}

async fn present(
    root: Joined,
    peers: std::sync::Weak<Machines>,
    binding: machine_link::Session,
    op: String,
    args: Option<Value>,
) -> Result<Value> {
    let session = binding.launch.session_id.clone();
    let (mut tries, mut missed) = (0, false);
    let mut capture = loop {
        let (reader, binding, op, args) = (root.clone(), binding.clone(), op.clone(), args.clone());
        let read = move || reader.prepare_document(binding, op, args, missed);
        let prepared = tokio::task::spawn_blocking(read).await?;
        let late = match &prepared {
            Ok(Prepared::Read(c)) => matches!(c.origin, Origin::Transcript(_, false)),
            Err(error) => matches!(error.downcast_ref(), Some(Failure("not_found", _))),
            _ => false,
        };
        missed = prepared.is_err();
        // The request can overtake the last events of the worker.
        if late && tries < 8 {
            tries += 1;
            tokio::time::sleep(std::time::Duration::from_millis(125)).await;
            continue;
        }
        match prepared? {
            Prepared::Found(done) => return Ok(done),
            Prepared::Read(c) => break c,
        }
    };
    let text = match std::mem::replace(&mut capture.origin, Origin::Transcript(String::new(), true))
    {
        Origin::Transcript(text, _) => text,
        Origin::Checkout(place) => {
            let peers = peers.upgrade().ok_or_else(|| anyhow::anyhow!("offline"))?;
            // A prior receipt was checked before any Machine read. An id is
            // resolved only in the granted worker's actual checkout.
            if capture.path().is_none() {
                let view = machine_wire::CheckoutView::Tree {
                    root: place.root.clone(),
                    path: "specs/changes".into(),
                };
                let raw = peers
                    .clone()
                    .view(place.machine.clone(), session.clone(), view)
                    .await
                    .map_err(|_| anyhow::anyhow!("directory unavailable"))?;
                capture.resolve_change(serde_json::from_value(raw)?)?;
            }
            let path = capture.path().context("missing path")?;
            let text = super::reads::docs::file(&peers, &place, &session, path)
                .await?
                .context("file unavailable")?;
            capture.origin = Origin::Checkout(place);
            text
        }
    };
    // After entering the transaction, a lost answer is not proof that
    // nothing was stored. Only this number can settle it.
    Ok(
        match tokio::task::spawn_blocking(move || root.save_document(*capture, text)).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(error)) if error.is::<NoRoom>() || error.is::<Failure>() => return Err(error),
            _ => json!({"schema":1,"state":"error","error":{
                "code":"check_original_receipt","admission":"unknown",
                "message":"Check matrix_receipt with domain docs and the original operation."
            }}),
        },
    )
}
