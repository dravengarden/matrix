//! Canonical completion-notice formatting shared across the Call runner and
//! runtime non-delivery recovery so requeued notices always rebuild their
//! payload from the authoritative Call ledger record rather than trusting
//! worker-echoed content.

use std::fmt::Write as _;

use crate::managed_calls::{
    lifecycle::{Record, State},
    review::NOTIFY,
};

/// Whether a Call opted into parent completion notification (`labels.notify == "parent"`).
#[must_use]
pub fn wants_notice(record: &Record) -> bool {
    record
        .labels
        .get(NOTIFY)
        .is_some_and(|value| value == "parent")
}

/// How to correct a call the target refused before any agent ran. Fixed
/// text keyed by refusal detail: it never echoes the caller's paths, but an
/// agent can fix its input in one retry instead of guessing.
#[must_use]
pub fn input_hint(detail: &str) -> Option<&'static str> {
    Some(match detail {
        "context_unsupported" => {
            "every files entry must be a regular file inside root, not a directory or a symlink; list a directory's files one by one"
        }
        "context_unreadable" => {
            "a files entry does not exist under root on the target machine; pass existing paths relative to root"
        }
        "source_unavailable" => {
            "root must be an existing Git worktree inside a workspace this session may read"
        }
        "subdirectory_unsupported" => {
            "root must be the top of a Git worktree (git rev-parse --show-toplevel), not a subdirectory"
        }
        "not_a_repository" => "root must be a Git worktree",
        "unborn_head" => "root needs at least one commit",
        "base_not_found" => {
            "resolve base with git rev-parse in this worktree and pass the full SHA"
        }
        "nothing_to_review" => "commit or save the change, or pass base as the commit before it",
        "submodule_unsupported" => {
            "a submodule has local changes or an unsupported path; clean submodules are retained only as commit pointers, so review submodule contents from that submodule's own Git root"
        }
        "symlink_unsupported" => {
            "the worktree contains a symlink pointing outside root, which a snapshot cannot carry"
        }
        _ => return None,
    })
}

/// Format the canonical completion notice prompt text for a terminal Call.
#[must_use]
pub fn call_notice(record: &Record) -> String {
    let title = record
        .labels
        .get("title")
        .map(|title| format!(" ({title})"))
        .unwrap_or_default();
    let error = record
        .error
        .as_ref()
        .map(|error| format!(", error {}", error.code))
        .unwrap_or_default();
    let hint = record
        .error
        .as_ref()
        .and_then(|error| error.detail.as_deref())
        .and_then(input_hint)
        .map(|hint| format!(" No agent ran: {hint}, then start a new call."))
        .unwrap_or_default();
    let mut notice = format!(
        "[Matrix] Managed call {}{title} finished: {}{error}. Read it with matrix_read: \
         matrix.calls.result(\"{}\",{{offset:0,chars:12000}}). A running, failed or partial \
         review is never evidence of a clean review.{hint}",
        record.call_id,
        record.state.code(),
        record.call_id
    );
    if let Some(error) = &record.error {
        match (error.code.as_str(), error.detail.as_deref()) {
            ("refusal", Some("cyber_flag")) => notice.push_str(
                r#" The provider's safety filter withheld the result after the work ran; the same input on this provider will likely be refused again. Use another provider (for example provider:"claude-code") or narrow the request."#,
            ),
            ("review_incomplete", _) if record.state == State::Failed && record.purpose.is_review() => {
                if let Some(findings) = record
                    .result
                    .as_ref()
                    .and_then(|value| value.pointer("/structured/findings"))
                    .and_then(serde_json::Value::as_array)
                    .filter(|findings| !findings.is_empty())
                {
                    let _ = write!(notice, " Its result still holds {} findings: read them with calls.result before deciding whether to continue that child or start a fresh review.", findings.len());
                }
            }
            _ => {}
        }
    }
    notice
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_calls::lifecycle::CallError;
    use serde_json::json;

    fn failed_call(error: CallError) -> Record {
        serde_json::from_value(json!({
            "schema":1,"call_id":"call-1","request_id":"op","request_digest":"digest",
            "provider":"codex","purpose":"review","access":"read-only","labels":{},
            "placement":{"service_id":"s","parent_session_id":"p","parent_revision":"r",
                "machine_id":"m","workspace_id":"w","cwd":"/workspace"},
            "child_session_id":"child","state":"failed","revision":2,
            "created_at_ms":1,"updated_at_ms":2,"finished_at_ms":2,"error":error
        }))
        .unwrap()
    }

    #[test]
    fn notice_explains_provider_safety_refusal() {
        let mut call = failed_call(CallError::new("refusal", Some("cyber_flag".into())));
        assert!(call_notice(&call).ends_with(
            r#" The provider's safety filter withheld the result after the work ran; the same input on this provider will likely be refused again. Use another provider (for example provider:"claude-code") or narrow the request."#
        ));
        call.error = Some(CallError::new("refusal", None));
        assert!(!call_notice(&call).contains("safety filter"));
    }

    #[test]
    fn notice_counts_retained_findings_on_incomplete_reviews() {
        let mut call = failed_call(CallError::new("review_incomplete", None));
        for findings in [json!(null), json!([]), json!("invalid")] {
            call.result = Some(json!({"structured":{"findings":findings}}));
            assert!(!call_notice(&call).contains("Its result still holds"));
        }
        call.result = Some(json!({"structured":{"findings":[{},{}]}}));
        assert!(call_notice(&call).ends_with(
            " Its result still holds 2 findings: read them with calls.result before deciding whether to continue that child or start a fresh review."
        ));
        call.error = Some(CallError::new("structured_output_invalid", None));
        assert!(!call_notice(&call).contains("Its result still holds"));
    }

    #[test]
    fn completion_preserves_the_legacy_envelope_and_names_matrix_tools() {
        let call = failed_call(CallError::new("review_incomplete", None));
        let notice = call_notice(&call);
        assert!(notice.starts_with("[Matrix] Managed call call-1"));
        assert!(notice.contains("matrix_read: matrix.calls.result(\"call-1\""));
    }

    #[test]
    fn calls_vector_display() {
        for (code, detail, findings) in [
            ("review_incomplete", None, 2),
            ("invalid", Some("context_unreadable"), 0),
            ("refusal", Some("cyber_flag"), 0),
        ] {
            let mut record = failed_call(CallError::new(code, detail.map(str::to_owned)));
            record.labels.insert("title".into(), "Example".into());
            record.result = Some(json!({"structured":{"findings":vec![json!({});findings]}}));
            let fact = json!({"tag":"display","call_id":record.call_id,"title":record.labels["title"],
                "state":record.state,"review":record.purpose.is_review(),"findings":findings,"error":record.error});
            let answer = json!({"tag":"display","next":if record.state.terminal() {"result"} else {"wait"},
                "hint":detail.and_then(input_hint),"notice":call_notice(&record)});
            println!("CALLS_VECTOR {}", json!([code, fact, answer]));
        }
    }
}
