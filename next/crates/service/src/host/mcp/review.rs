//! review.start: fresh reviews and the selected file on a Review fork.
use super::{
    Ask, Door, Family,
    answer::{no, ok, refused, uncertain},
    calls::{self, Mode},
    help::Topic,
};
use crate::join::calls as join;
use serde_json::{Value, json};

pub(super) const FAMILY: Family = Family {
    operations: &["review.start"],
    receipts: None,
    open: |door| door.policy.mode == super::calls::Mode::Reviews,
    answer: |door, ask| Box::pin(answer(door, ask)),
};

pub(super) const SELECTION_HELP: &str = "On the active Review fork use matrix_execute with action review.start {files,focus?,task?,base?,root?,notify?,title?,provider?,risk?} and a stable operation, files:[selected path], focus and notify:true. Omit provider and risk. Copy task, base and root exactly when supplied. The service captures that file at the original checkout. After an uncertain reply check the receipt of the same operation.";

pub(super) const TOPIC: Topic = Topic {
    name: "review",
    open: |door| door.policy.mode != Mode::List,
    value: |door| json!({"types":calls::text(door) + &selection(door)}),
    actions: selection,
    cards: &[("review.start", |door| {
        String::from("review.start {focus?,design?} starts a fresh review.") + &selection(door)
    })],
};

fn selection(door: &Door) -> String {
    if door.selection {
        format!("\n// {SELECTION_HELP}\n")
    } else {
        String::new()
    }
}

async fn answer(door: Door, ask: Ask) -> Value {
    if ask.arguments.get("files").is_none() {
        return super::calls::answer(door, ask).await;
    }
    if !door.selection {
        return super::help::missing("review.start");
    }
    let Ask {
        arguments,
        operation: Some(op),
        ..
    } = ask
    else {
        return no("invalid_argument");
    };
    let Door {
        root,
        policy,
        binding,
        peers,
        ..
    } = door;
    let Some(worker) = binding.worker else {
        return no("worker_unavailable");
    };
    let capture = |machine, session, view| async move {
        peers
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("unavailable"))?
            .view(machine, session, view)
            .await
            .map_err(|_| anyhow::anyhow!("snapshot unavailable"))
    };
    match join::selection::start(
        &root,
        &binding.launch.session_id,
        worker,
        arguments,
        op,
        policy.limits,
        capture,
    )
    .await
    {
        Ok(v) => ok(v),
        Err(e) if e.is::<join::ToolLimit>() => no("tool_limit"),
        Err(e) if e.is::<join::PresetDenied>() => refused(
            "preset_refused",
            "The review model is outside the session or owner settings.",
        ),
        Err(e) if e.is::<join::selection::BeforeSubmission>() => refused(
            "selection_not_submitted",
            "No review was submitted. Use review.start in the active Review fork turn with its original task, checkout and one selected file. Use routine risk and no preset. Check that the snapshot is available.",
        ),
        Err(_) => uncertain(),
    }
}
