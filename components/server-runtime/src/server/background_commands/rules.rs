//! How a command ends, as far as it depends on nothing but its record and what
//! the Machine said.
use super::format_completion_notice;
use crate::machine_control::background_command::terminal_status_to_state;
use crate::machine_protocol::background_command::TerminalReport;
use crate::store::background_commands::{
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
    let state = terminal_status_to_state(report.status);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::background_commands::{AdmitBackgroundCommand, rules::admitted};

    fn notice(command: &str) -> String {
        let new = AdmitBackgroundCommand {
            command_id: "bg-1".into(),
            session_id: "s".into(),
            owner_user_id: "owner".into(),
            provider_account_id: String::new(),
            target_machine_id: "host-b".into(),
            operation_id: "o".into(),
            args_hash: "h".into(),
            expected_clear_generation: None,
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
