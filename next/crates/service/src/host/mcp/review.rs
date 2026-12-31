//! review.start: the review of a selected file on the Review fork.
use super::{
    Ask, Door, Family,
    answer::{no, ok, refused, uncertain},
    help,
};
use crate::join::calls;
use serde_json::Value;

pub(super) const FAMILY: Family = Family {
    operations: &["review.start"],
    receipts: None,
    open: |door| door.policy.mode == super::calls::Mode::Reviews,
    answer: |door, ask| Box::pin(answer(door, ask)),
};

pub(super) const SELECTION_HELP: &str = "On the active Review fork use matrix_execute with action review.start {files,focus?,task?,base?,root?,notify?,title?,provider?,risk?} and a stable operation, files:[selected path], focus and notify:true. Omit provider and risk. Copy task, base and root exactly when supplied. The service captures that file at the original checkout. After an uncertain reply check the receipt of the same operation.";

/// Exactly this help was always answered before anything else is checked.
pub(super) fn only_help(raw: &Value) -> bool {
    raw["kind"] == "agent_read"
        && raw["language"] == "js"
        && raw["code"] == r#"return await cowboy.api.help("review.start");"#
}

pub(super) fn names_review(code: &str) -> bool {
    help::known(code)
        && help::topics(code).is_some_and(|t| {
            t.split(',')
                .any(|t| matches!(t.trim(), "review" | "review.start"))
        })
}

async fn answer(door: Door, ask: Ask) -> Value {
    if ask.arguments.get("files").is_none() {
        return super::calls::answer(door, ask).await;
    }
    if !door.selection {
        return no("unsupported_action");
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
    match calls::selection::start(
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
        Err(e) if e.is::<calls::ToolLimit>() => no("tool_limit"),
        Err(e) if e.is::<calls::PresetDenied>() => refused(
            "preset_refused",
            "The review model is outside the session or owner settings.",
        ),
        Err(e) if e.is::<calls::selection::BeforeSubmission>() => refused(
            "selection_not_submitted",
            "No review was submitted. Use review.start in the active Review fork turn with its original task, checkout and one selected file. Use routine risk and no preset. Check that the snapshot is available.",
        ),
        Err(_) => uncertain(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_review_fork_hears_of_its_action_in_any_help() {
        let code = |t: &str| format!("return await cowboy.api.help({});", json!(t));
        for t in [
            "review",
            "calls,review",
            "review.start",
            "calls, review.start",
        ] {
            assert!(names_review(&code(t)), "{t}");
        }
        for t in ["calls", "index", "review,unknown"] {
            assert!(!names_review(&code(t)), "{t}");
        }
    }
}
