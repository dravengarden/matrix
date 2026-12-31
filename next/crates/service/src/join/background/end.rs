//! How a command ends, as far as it depends on nothing but its record and what
//! the Machine said.
use super::types::{BackgroundCommandRecord, COMMAND_PREVIEW_MAX_BYTES};
use machine_wire::background_command::TerminalReport;
const NOTICE_TAIL_MAX_CHARS: usize = 2_048;
use super::types::{
    BackgroundCleanupState as Cleanup, BackgroundCommandRecord as Record,
    BackgroundCommandState as State, SettleBackgroundCommand,
};

/// The Machine reported the end. The caller's own stop needs no notice.
pub fn reported(
    record: &Record,
    report: TerminalReport,
    notice: bool,
    now_ms: i64,
) -> SettleBackgroundCommand {
    let state = State::parse(report.status.as_str()).expect("wire and stored states agree");
    let own_stop = record.state == State::Stopping && state == State::Stopped;
    let preview = (!report.output_tail.is_empty()).then_some(report.output_tail);
    let end = SettleBackgroundCommand {
        command_id: record.command_id.clone(),
        state,
        cleanup_state: if report.cleanup_confirmed {
            Cleanup::Confirmed
        } else {
            Cleanup::Unconfirmed
        },
        exit_code: report.exit_code,
        reason: report.reason,
        output_preview: preview,
        output_total_bytes: i64::try_from(report.output_total_bytes).unwrap_or(i64::MAX),
        output_truncated: report.output_truncated,
        finished_at_ms: report.finished_at_ms,
        now_ms,
        enqueue_notice: false,
        notice_text: None,
    };
    told(record, end, notice && !own_stop)
}

/// The Machine did not start it, and never will.
pub fn refused(
    record: &Record,
    code: &str,
    message: &str,
    notice: bool,
    now_ms: i64,
) -> SettleBackgroundCommand {
    let reason = format!("{code}: {message}");
    let mut end = gone(record, State::Failed, reason, now_ms);
    (end.output_total_bytes, end.output_truncated) = (0, false);
    told(record, end, notice)
}

/// The Machine does not know it, and has made sure that it never starts.
pub fn missing(record: &Record, now_ms: i64) -> SettleBackgroundCommand {
    let (state, reason) = if record.state == State::Starting {
        (State::Failed, "not_found_tombstoned")
    } else {
        (State::Interrupted, "unit_missing_tombstoned")
    };
    told(record, gone(record, state, reason.into(), now_ms), true)
}

/// It was stopped together with others, and nobody waits for a notice.
pub fn stopped(record: &Record, reason: String, now_ms: i64) -> SettleBackgroundCommand {
    gone(record, State::Stopped, reason, now_ms)
}

fn gone(record: &Record, state: State, reason: String, now_ms: i64) -> SettleBackgroundCommand {
    SettleBackgroundCommand {
        command_id: record.command_id.clone(),
        state,
        cleanup_state: Cleanup::Confirmed,
        exit_code: None,
        reason: Some(reason),
        output_preview: None,
        output_total_bytes: record.output_total_bytes,
        output_truncated: record.output_truncated,
        finished_at_ms: now_ms,
        now_ms,
        enqueue_notice: false,
        notice_text: None,
    }
}

/// The text shows the end as it was reported, before the Store shortens it.
fn told(
    record: &Record,
    mut end: SettleBackgroundCommand,
    notice: bool,
) -> SettleBackgroundCommand {
    if notice {
        let mut shown = record.clone();
        shown.state = end.state;
        shown.cleanup_state = end.cleanup_state;
        shown.exit_code = end.exit_code;
        shown.reason.clone_from(&end.reason);
        if end.output_preview.is_some() {
            shown.output_preview.clone_from(&end.output_preview);
        }
        shown.output_total_bytes = end.output_total_bytes;
        shown.output_truncated = end.output_truncated;
        shown.finished_at_ms = Some(end.finished_at_ms);
        end.notice_text = Some(format_completion_notice(&shown));
    }
    end.enqueue_notice = notice;
    end
}

/// Format the structured `[Matrix]` completion notice injected into the session
/// transcript when a background command reaches a terminal state.
#[must_use]
pub fn format_completion_notice(record: &BackgroundCommandRecord) -> String {
    let duration_ms = match (
        record.started_at_ms.or(Some(record.created_at_ms)),
        record.finished_at_ms,
    ) {
        (Some(start), Some(end)) => end.saturating_sub(start),
        _ => 0,
    };
    let mut lines = vec![format!(
        "[Matrix] Background command {} finished with status={}",
        record.command_id,
        record.state.as_str()
    )];
    let mut meta = Vec::new();
    if let Some(code) = record.exit_code {
        meta.push(format!("exit_code={code}"));
    }
    if let Some(reason) = record.reason.as_deref().filter(|r| !r.is_empty()) {
        meta.push(format!("reason={reason}"));
    }
    meta.push(format!("duration_ms={duration_ms}"));
    meta.push(format!("output_bytes={}", record.output_total_bytes));
    if record.output_truncated {
        meta.push("truncated=true".to_owned());
    }
    lines.push(meta.join(" "));
    if !record.command_preview.is_empty() {
        // A cut loses up to three more bytes, so that no character is split. The
        // row does not say whether a text of just this length was cut.
        let cut = if record.command_preview.len() + 3 >= COMMAND_PREVIEW_MAX_BYTES {
            format!(" (may be cut, only its first {COMMAND_PREVIEW_MAX_BYTES} bytes are kept)")
        } else {
            String::new()
        };
        lines.push(format!("command{cut}: {}", record.command_preview));
    }
    if let Some(preview) = record.output_preview.as_deref().filter(|s| !s.is_empty()) {
        let tail: String = if preview.chars().count() > NOTICE_TAIL_MAX_CHARS {
            let skip = preview.chars().count() - NOTICE_TAIL_MAX_CHARS;
            format!("...{}", preview.chars().skip(skip).collect::<String>())
        } else {
            preview.to_owned()
        };
        lines.push("output_tail:".to_owned());
        lines.push(tail);
    }
    lines.push(format!(
        "Use cowboy.commands.read(\"{}\") or commands.read for full output.",
        record.command_id
    ));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::super::{rules::admitted, types::AdmitBackgroundCommand};
    use super::*;

    fn notice(command: &str) -> String {
        let new = AdmitBackgroundCommand {
            command_id: "bg-1".into(),
            session_id: "s".into(),
            owner_user_id: "owner".into(),
            provider_account_id: String::new(),
            target_machine_id: "host-b".into(),
            operation_id: "o".into(),
            args_hash: "h".into(),
            command_preview: command.into(),
            cwd: "/tmp".into(),
            deadline_ms: 9,
            now_ms: 1,
        };
        missing(&admitted(new, 0), 5).notice_text.unwrap()
    }

    /// An agent must not take a cut command for the whole one and run it.
    #[test]
    fn a_cut_command_is_marked() {
        let below = "x".repeat(500);
        assert!(notice(&below).contains(&format!("\ncommand: {below}\n")));
        let mark = "\ncommand (may be cut, only its first 512 bytes are kept): ";
        for (above, kept) in [
            ("x".repeat(513), "x".repeat(512)),
            // Only 509 bytes are kept, because the next character has four.
            (
                format!("{}{}", "x".repeat(509), "\u{1f600}"),
                "x".repeat(509),
            ),
        ] {
            let text = notice(&above);
            assert!(text.contains(&format!("{mark}{kept}\n")), "{text}");
        }
    }
}
