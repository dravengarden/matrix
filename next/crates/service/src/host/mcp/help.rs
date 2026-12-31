//! What matrix_read answers: the help texts and an enabled skill.
use super::{
    Door,
    answer::{no, ok},
    calls::{HELP, LIST_HELP, Mode, ROUTING},
    review,
};
use serde_json::{Value, json};

// Only the literal help request emitted by the worker shim. A batch describes
// the same small surface once, without evaluating the submitted program.
pub(super) fn topics(code: &str) -> Option<String> {
    let encoded = code
        .strip_prefix("return await cowboy.api.help(")?
        .strip_suffix(");")?;
    serde_json::from_str(encoded).ok()
}

pub(super) fn known(code: &str) -> bool {
    let Some(topics) = topics(code) else {
        return false;
    };
    let mut seen = Vec::new();
    topics.len() <= 96
        && topics.split(',').map(str::trim).all(|topic| {
            if seen.len() == 4 || seen.contains(&topic) {
                return false;
            }
            seen.push(topic);
            matches!(
                topic,
                "index"
                    | "actions"
                    | "skills"
                    | "read"
                    | "docs"
                    | "review"
                    | "review.start"
                    | "calls"
                    | "calls.start"
                    | "calls.list"
                    | "calls.capabilities"
                    | "calls.inspect"
                    | "calls.wait"
                    | "calls.observe"
                    | "calls.get"
                    | "calls.result"
                    | "calls.continue"
                    | "calls.cancel"
                    | "receipts.get"
            )
        })
}

pub(super) fn read(
    door: &Door,
    code: &str,
    language: Option<&str>,
    timeout_ms: Option<u64>,
) -> Value {
    let root = &door.root;
    let session = &door.binding.launch.session_id;
    if language != Some("js") || !timeout_ms.is_none_or(|n| (1..=60000).contains(&n)) {
        return no("only_calls_help");
    }
    if root.settings_integration
        && let Some(id) = crate::join::skills::requested(code)
    {
        return match root.load_skill(session, id) {
            Ok(data) => ok(data),
            Err(_) => no("skill_unavailable"),
        };
    }
    if !known(code) {
        return no("only_calls_help");
    }
    if door.policy.mode == Mode::List {
        return ok(json!(LIST_HELP));
    }
    let mut text = String::from(HELP);
    if root.settings_agents {
        if let Ok(Some(provider)) = root.preferred_target(session) {
            text.push_str(&format!(" Preferred provider is {provider}."));
        }
        if root.session_tiers
            && let Ok(pins) = root.task_presets(session)
        {
            text.push_str(&format!(" Owner-selected task presets are {pins}."));
        }
    }
    let reviews = match door.policy.mode {
        Mode::Reviews if root.review_routing => ROUTING,
        Mode::Reviews => " For purpose review provide two full commit IDs without a preset.",
        _ => " Reviews are disabled.",
    };
    text.push_str(reviews);
    text.push_str(" General read programs are unavailable. Use skills/list for enabled skills.");
    if door.docs {
        text.push_str(" docs.present takes {source:{kind:workspace_file,path,revision_label?},title?,summary?,request_feedback?}. Legacy kind=vasco_spec accepts path or change_id. Use a relative path in this session's readable checkout. Presents an immutable snapshot with Open Review and Bilingual. Check matrix_receipt with domain docs and the same operation.");
    } else {
        text.push_str(" docs.present is unavailable.");
    }
    if door.selection && review::names_review(code) {
        text.push_str(&format!(" {}", review::SELECTION_HELP));
    } else if code == r#"return await cowboy.api.help("review.start");"# {
        text.push_str(" Selection review.start is unavailable here.");
    }
    ok(json!(text))
}
