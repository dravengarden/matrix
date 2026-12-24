//! What happens to the record of a command, apart from any database. The
//! statements in `queries.rs` do the same, and a test compares them.
use super::types::{
    AdmitBackgroundCommand, BackgroundCleanupState as Cleanup, BackgroundCommandRecord as Record,
    BackgroundCommandState as State, COMMAND_PREVIEW_MAX_BYTES, MAX_CONCURRENT_PER_OWNER,
    MAX_CONCURRENT_PER_SESSION, MAX_STARTS_PER_SESSION_HOUR, OUTPUT_PREVIEW_MAX_BYTES,
    REASON_MAX_BYTES, SettleBackgroundCommand, sanitize_store_text,
};

pub const CWD_MAX_BYTES: usize = 4096;

/// How many commands there are before a new one starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub session_active: i64,
    pub owner_active: i64,
    /// Started by the session in the last hour.
    pub session_hour: i64,
}

/// Why one more command may not start.
#[must_use]
pub fn over_limit(counts: Counts) -> Option<(&'static str, String)> {
    let Counts {
        session_active,
        owner_active,
        session_hour,
    } = counts;
    if session_active >= MAX_CONCURRENT_PER_SESSION {
        return Some((
            "session_capacity",
            format!(
                "session already has {session_active}/{MAX_CONCURRENT_PER_SESSION} active background commands"
            ),
        ));
    }
    if owner_active >= MAX_CONCURRENT_PER_OWNER {
        return Some((
            "owner_capacity",
            format!(
                "owner already has {owner_active}/{MAX_CONCURRENT_PER_OWNER} active background commands"
            ),
        ));
    }
    (session_hour >= MAX_STARTS_PER_SESSION_HOUR).then(|| {
        (
            "rate_limited",
            format!(
                "session exceeded {MAX_STARTS_PER_SESSION_HOUR} background command starts per hour"
            ),
        )
    })
}

/// The record of a command that may start.
#[must_use]
pub fn admitted(new: AdmitBackgroundCommand, clear_generation: i64) -> Record {
    Record {
        command_preview: sanitize_store_text(&new.command_preview, COMMAND_PREVIEW_MAX_BYTES),
        cwd: sanitize_store_text(&new.cwd, CWD_MAX_BYTES),
        command_id: new.command_id,
        session_id: new.session_id,
        owner_user_id: new.owner_user_id,
        provider_account_id: new.provider_account_id,
        target_machine_id: new.target_machine_id,
        operation_id: new.operation_id,
        args_hash: new.args_hash,
        clear_generation,
        state: State::Starting,
        cleanup_state: Cleanup::Pending,
        exit_code: None,
        reason: None,
        output_preview: None,
        output_total_bytes: 0,
        output_truncated: false,
        created_at_ms: new.now_ms,
        started_at_ms: None,
        deadline_ms: new.deadline_ms,
        finished_at_ms: None,
        updated_at_ms: new.now_ms,
    }
}

impl Record {
    /// It runs, or something it started may still be there.
    #[must_use]
    pub fn is_held(&self) -> bool {
        self.state.is_active() || self.cleanup_state != Cleanup::Confirmed
    }

    fn touch(&mut self, now_ms: i64) {
        self.updated_at_ms = now_ms.max(self.updated_at_ms + 1);
    }

    /// Only a command that is starting can begin to run.
    pub fn run(&mut self, started_at_ms: i64, deadline_ms: i64, now_ms: i64) {
        if self.state == State::Starting {
            self.state = State::Running;
            self.started_at_ms = Some(started_at_ms);
            self.deadline_ms = deadline_ms;
            self.touch(now_ms);
        }
    }

    pub fn stop(&mut self, now_ms: i64) {
        if matches!(self.state, State::Starting | State::Running) {
            self.state = State::Stopping;
            self.touch(now_ms);
        }
    }

    pub fn clean(&mut self, now_ms: i64) {
        if self.cleanup_state != Cleanup::Confirmed {
            self.cleanup_state = Cleanup::Confirmed;
            self.touch(now_ms);
        }
    }

    /// Whether it ended now. The first end stays, and only its cleanup can
    /// still be confirmed.
    pub fn settle(&mut self, end: &SettleBackgroundCommand) -> bool {
        if self.state.is_terminal() {
            if end.cleanup_state == Cleanup::Confirmed {
                self.clean(end.now_ms);
            }
            return false;
        }
        let reason = end.reason.as_deref();
        let preview = end.output_preview.as_deref();
        self.state = end.state;
        self.cleanup_state = end.cleanup_state;
        self.exit_code = end.exit_code;
        self.reason = reason.map(|text| sanitize_store_text(text, REASON_MAX_BYTES));
        if let Some(text) = preview {
            self.output_preview = Some(sanitize_store_text(text, OUTPUT_PREVIEW_MAX_BYTES));
        }
        self.output_total_bytes = self.output_total_bytes.max(end.output_total_bytes);
        self.output_truncated = end.output_truncated;
        self.finished_at_ms = self.finished_at_ms.or(Some(end.finished_at_ms));
        self.touch(end.now_ms);
        true
    }
}
