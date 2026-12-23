//! Evidence of the time Matrix adds to each execution-backend call.
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::Value;

use super::Client;

/// One ordinary output poll is recorded per session and window.
const POLL_WINDOW: Duration = Duration::from_secs(60);
/// A poll with at least this much overhead is always recorded.
const SLOW_POLL_MS: f64 = 1_000.0;

/// Every running command is read in a loop, so a remote session makes several
/// `process/read` calls a second. Recording each one filled a target's local
/// log store with these records alone (94% of its bytes) and cut a seven-day
/// retention to under a day.
#[derive(Default)]
pub(super) struct PollWindow(Mutex<Window>);

#[derive(Default)]
struct Window {
    recorded_at: Option<Instant>,
    coalesced: u64,
}

impl PollWindow {
    /// The number of polls folded since the previous record when this call is
    /// to be recorded, or `None` when it is folded itself.
    fn admit(&self, method: &str, overhead_ms: f64, now: Instant) -> Option<u64> {
        if method != "process/read" {
            return Some(0);
        }
        let mut window = self.0.lock();
        let open = window
            .recorded_at
            .is_some_and(|at| now.saturating_duration_since(at) < POLL_WINDOW);
        if open && overhead_ms < SLOW_POLL_MS {
            window.coalesced += 1;
            return None;
        }
        window.recorded_at = Some(now);
        Some(std::mem::take(&mut window.coalesced))
    }
}

impl Client {
    /// One tool call's overhead: its whole duration less the time the
    /// backend spent on it, which includes the command itself and any wait
    /// the caller requested (a long-polled read). Removes the keeper's
    /// duration member, so clients see the backend's reply unchanged.
    pub(super) fn observe_tool_call(
        &self,
        method: &str,
        operation: &str,
        started: Instant,
        reply: &mut Value,
    ) {
        let total_ms = started.elapsed().as_secs_f64() * 1000.0;
        let executed_ms = reply
            .as_object_mut()
            .and_then(|object| object.remove(crate::execution_protocol::EXECUTED_MS))
            .and_then(|value| value.as_u64());
        // Without backend timing a long poll's own wait is indistinguishable
        // from overhead, so it never counts as slow.
        let overhead_ms = executed_ms.map(|ms| (total_ms - ms as f64).max(0.0));
        let Some(coalesced) =
            self.poll_overhead
                .admit(method, overhead_ms.unwrap_or_default(), Instant::now())
        else {
            return;
        };
        match (executed_ms, overhead_ms) {
            // `duration_ms` is the metric: `matrix logs metrics` histograms it
            // per event, so this event's histogram is the added overhead. The
            // local store keeps it, the journal does not
            // (logs::EVIDENCE_ONLY).
            (Some(executed_ms), Some(duration_ms)) => tracing::info!(
                target: "cowboy::evidence",
                event_name = signal_codes::SignalCode::CowboyExecutionToolOverhead.as_str(),
                session = %self.session,
                method,
                %operation,
                duration_ms,
                total_ms,
                executed_ms,
                count = coalesced + 1,
                "execution tool call overhead"
            ),
            // A keeper that predates timing: only the whole duration is known.
            _ => tracing::info!(
                target: "cowboy::evidence",
                event_name = signal_codes::SignalCode::CowboyExecutionToolUntimed.as_str(),
                session = %self.session,
                method,
                %operation,
                total_ms,
                count = coalesced + 1,
                "execution tool call without backend timing"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_output_polls_fold_into_one_record_per_window() {
        let window = PollWindow::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(window.admit("process/read", 180.0, at(0)), Some(0));
        assert_eq!(window.admit("process/read", 180.0, at(400)), None);
        assert_eq!(window.admit("process/read", 180.0, at(800)), None);
        // Other calls and slow polls keep a record of their own.
        assert_eq!(window.admit("process/start", 180.0, at(900)), Some(0));
        assert_eq!(window.admit("process/read", 1_200.0, at(1_000)), Some(2));
        assert_eq!(window.admit("process/read", 180.0, at(1_400)), None);
        assert_eq!(window.admit("process/read", 180.0, at(61_000)), Some(1));
    }
}
