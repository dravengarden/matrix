//! docs.present: a file of the session's checkout as a card in the conversation.
use super::{
    Ask, Door, Family,
    answer::{no, refused},
    help::Topic,
};
use crate::{generated::FilePart, host::machine::Machines, join::Joined};
use anyhow::Result;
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
        json!({"types":text})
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

// The old text without the sources, fields and card states that are missing here.
const DOCS_ACTION: &str = r#"// Present reviewable workspace documents or Markdown plans via docs.present instead of copying into standalone Drafts.
// matrix_execute({action:"docs.present",operation,arguments:{source:{kind:"workspace_file"|"vasco_spec",path?,change_id?,revision_label?},title?,summary?,request_feedback?:boolean}}).
// workspace_file: relative path in this session's readable checkout. Presents an immutable snapshot with Open Review and Bilingual.
// vasco_spec: supply a workspace path or a unique change_id for the spec.
// Set request_feedback:true when waiting on human review/approval.
// Receipt: matrix_receipt({domain:"docs",operation}).
// Replay identical operation/input; a pending receipt never authorizes a second presentation.
"#;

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
            if let Some(crate::join::present::Failure(code,message))=error.downcast_ref(){
                return json!({"schema":1,"state":"error","error":{"code":code,"message":message}});
            }
            if error.is::<crate::join::present::NoRoom>() {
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
    use crate::join::present::Prepared;
    use anyhow::ensure;
    let session = binding.launch.session_id.clone();
    let reader = root.clone();
    let mut capture =
        match tokio::task::spawn_blocking(move || reader.prepare_document(binding, op, args))
            .await??
        {
            Prepared::Found(done) => return Ok(done),
            Prepared::Read(c) => c,
        };
    let peers = peers.upgrade().ok_or_else(|| anyhow::anyhow!("offline"))?;
    // A prior receipt was checked before any Machine read. An id is
    // resolved only in the granted worker's actual checkout.
    if capture.path().is_none() {
        let view = machine_wire::CheckoutView::Tree {
            root: capture.place.root.clone(),
            path: "specs/changes".into(),
        };
        let raw = peers
            .clone()
            .view(capture.place.machine.clone(), session.clone(), view)
            .await
            .map_err(|_| anyhow::anyhow!("directory unavailable"))?;
        capture.resolve_change(serde_json::from_value(raw)?)?;
    }
    let mut text = String::new();
    let mut revision = None;
    for _ in 0..32 {
        let view = machine_wire::CheckoutView::File {
            path: capture
                .path()
                .ok_or_else(|| anyhow::anyhow!("missing path"))?
                .into(),
            root: capture.place.root.clone(),
            offset: text.len() as u64,
            revision: revision.clone(),
        };
        let raw = peers
            .clone()
            .view(capture.place.machine.clone(), session.clone(), view)
            .await
            .map_err(|_| anyhow::anyhow!("file unavailable"))?;
        let part: FilePart = serde_json::from_value(raw)?;
        ensure!(
            part.binary != Some(true)
                && part.limited != Some(true)
                && part.media.is_none()
                && !part.text.is_empty()
                && !part.text.contains('\0')
                && part.size <= 1048576
                && revision.as_ref().is_none_or(|r| r == &part.revision),
            "incomplete file"
        );
        revision = Some(part.revision);
        text.push_str(&part.text);
        let offset = text.len() as u64;
        if part.next.is_none() {
            ensure!(offset == part.size, "file changed");
            // After entering the transaction, a lost answer is not proof
            // that nothing was stored. Only this number can settle it.
            return Ok(
                match tokio::task::spawn_blocking(move || root.save_document(*capture, text)).await
                {
                    Ok(Ok(answer)) => answer,
                    Ok(Err(error)) if error.is::<crate::join::present::NoRoom>() => {
                        return Err(error);
                    }
                    _ => json!({"schema":1,"state":"error","error":{
                        "code":"check_original_receipt","admission":"unknown",
                        "message":"Check matrix_receipt with domain docs and the original operation."
                    }}),
                },
            );
        }
        ensure!(
            part.next == Some(offset) && offset < part.size,
            "wrong offset"
        );
    }
    anyhow::bail!("too many parts")
}
