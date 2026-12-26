//! Honor the agent's `ScheduleWakeup` tool — fire a wake-prompt at the scheduled
//! time.
//!
//! `ScheduleWakeup` is a built-in Claude Code `/loop` tool: in a normal CLI the
//! loop runtime re-invokes the agent at the scheduled time. Under cowboy's ACP
//! driving COWBOY is the runtime, but it used to ignore the tool, so the wakeup
//! never fired — the agent's deferred work latched until the next user message,
//! which it then *consumed* ("I asked X, got a stale self-check, my message went
//! unanswered"). cowboy sees the `ScheduleWakeup` `tool_call` in the ACP stream
//! (`acp.rs` intercepts it, extracts `{prompt, delaySeconds}`) and routes an
//! [`ScheduleCmd::Arm`] here.
//!
//! A single background task holds ONE pending wakeup per session (latest wins —
//! the `/loop` re-arms each turn) and fires it via [`Hub::submit`], so the wakeup
//! runs as its OWN turn (idle → dispatch, busy → queue) and never piggybacks on a
//! user message. One task + sleep-until-next keeps timers O(1) in session count.

use std::collections::HashMap;

use tokio::sync::mpsc;

/// Marks a fired-wakeup prompt's echo so the UI can render it as a "↻ scheduled
/// wakeup" note rather than a user bubble.
pub use crate::agent_model::WAKEUP_PREFIX;
use crate::core::Hub;
use crate::matrix_session_rules::Now;
use crate::matrix_session_rules::schedule::{self, Due, OVERDUE_GAP_MS, Timer};

/// Command to the scheduler task.
pub enum ScheduleCmd {
    /// Arm (replace) a session's pending wakeup. `fire_at_ms` is epoch ms.
    Arm {
        session_id: String,
        generation: u64,
        fire_at_ms: i64,
        prompt: String,
    },
    /// A human turn arrived → reset that session's consecutive-fire guard.
    HumanTurn { session_id: String },
    /// So many wakeups came since then, as the actor of this session counted.
    Unattended { session_id: String, count: u32 },
    /// Arm (replace) a user-scheduled DRAFT's timer. Distinct from `Arm`: a
    /// session can hold many scheduled drafts (keyed by draft id), each fires
    /// once by activating the draft (see `Hub::fire_scheduled_draft`), and the
    /// absolute `fire_at_ms` is NOT clamped to the wakeup band.
    ArmDraft {
        session_id: String,
        draft_id: String,
        fire_at_ms: i64,
    },
    /// Cancel a scheduled draft's timer (unscheduled / removed / activated).
    CancelDraft {
        session_id: String,
        draft_id: String,
    },
}

/// Identity of a pending timer. Wakeups are one-per-session (latest wins, the
/// `/loop` re-arms each turn); scheduled drafts are one-per-draft.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Wakeup(String),
    Draft(String, String),
}

/// What a fired timer does.
enum Action {
    /// Fire the agent's wakeup prompt as its own turn (runaway-guarded).
    Wakeup {
        session_id: String,
        generation: u64,
        prompt: String,
    },
    /// Activate a user-scheduled draft (one-shot, not guarded).
    Draft {
        session_id: String,
        draft_id: String,
    },
}

struct Pending {
    timer: Timer,
    action: Action,
}

impl Pending {
    fn new(fire_at_ms: i64, action: Action) -> Self {
        Self {
            timer: Timer::armed(fire_at_ms, Now::from_unix_ms(now_ms())),
            action,
        }
    }

    fn session_id(&self) -> &str {
        match &self.action {
            Action::Wakeup { session_id, .. } | Action::Draft { session_id, .. } => session_id,
        }
    }
}

/// Absolute fire time (epoch ms) for a `delaySeconds`, clamped to the tool's
/// own bounds. Computed at intercept time — the delay runs from when the agent
/// called the tool, which is ≈ now.
#[must_use]
pub fn fire_at_from_delay(delay_seconds: i64) -> i64 {
    schedule::wakeup_at(delay_seconds, Now::from_unix_ms(now_ms()))
}

fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Background task: own the pending-wakeup table and fire due ones via
/// `Hub::submit`. Returns when the command channel closes (Hub dropped).
pub async fn run_scheduler(hub: Hub, rx: mpsc::Receiver<ScheduleCmd>) {
    run_scheduler_with_gap(hub, rx, OVERDUE_GAP_MS).await;
}

/// [`run_scheduler`] with another gap between overdue timers of one account.
pub async fn run_scheduler_with_gap(
    hub: Hub,
    mut rx: mpsc::Receiver<ScheduleCmd>,
    overdue_gap_ms: i64,
) {
    let mut timers = Timers {
        hub,
        overdue_gap_ms,
        pending: HashMap::new(),
        fires: HashMap::new(),
    };
    loop {
        let next_delay = timers.next_delay();
        tokio::select! {
            cmd = rx.recv() => match cmd {
                None => return,
                Some(cmd) => {
                    timers.hub.refill_scheduler();
                    timers.apply(cmd);
                }
            },
            // Only armed when something is pending; fires the soonest-due batch.
            () = async { tokio::time::sleep(next_delay.unwrap_or_default()).await },
                if next_delay.is_some() => timers.fire_due(),
        }
    }
}

struct Timers {
    hub: Hub,
    overdue_gap_ms: i64,
    pending: HashMap<Key, Pending>,
    /// Consecutive autonomous wakeup fires since the last human turn, per
    /// session. A session absent here is counted from its recorded dispatches,
    /// so a restart does not start the count again.
    fires: HashMap<String, u32>,
}

impl Timers {
    fn next_delay(&self) -> Option<std::time::Duration> {
        let now = now_ms();
        self.pending
            .values()
            .map(|p| (p.timer.not_before_ms - now).max(0))
            .min()
            .map(|ms| std::time::Duration::from_millis(u64::try_from(ms).unwrap_or(0)))
    }

    fn apply(&mut self, cmd: ScheduleCmd) {
        match cmd {
            ScheduleCmd::Arm {
                session_id,
                generation,
                fire_at_ms,
                prompt,
            } => {
                let key = Key::Wakeup(session_id.clone());
                let armed = self
                    .pending
                    .get(&key)
                    .and_then(|armed| match &armed.action {
                        Action::Wakeup { generation, .. } => Some(*generation),
                        Action::Draft { .. } => None,
                    });
                if schedule::replaces(armed, generation) {
                    let action = Action::Wakeup {
                        session_id,
                        generation,
                        prompt,
                    };
                    self.pending.insert(key, Pending::new(fire_at_ms, action));
                }
            }
            ScheduleCmd::HumanTurn { session_id } => {
                self.fires.insert(session_id, 0);
            }
            ScheduleCmd::Unattended { session_id, count } => {
                self.fires.insert(session_id, count);
            }
            ScheduleCmd::ArmDraft {
                session_id,
                draft_id,
                fire_at_ms,
            } => {
                self.pending.insert(
                    Key::Draft(session_id.clone(), draft_id.clone()),
                    Pending::new(
                        fire_at_ms,
                        Action::Draft {
                            session_id,
                            draft_id,
                        },
                    ),
                );
            }
            ScheduleCmd::CancelDraft {
                session_id,
                draft_id,
            } => {
                self.pending.remove(&Key::Draft(session_id, draft_id));
            }
        }
    }

    /// Fire what is due, oldest first. An overdue timer waits until its
    /// account's previous one is a gap away, and until its session's Machine
    /// is back: prompts queued before that would all leave when it reconnects.
    fn fire_due(&mut self) {
        let now = now_ms();
        let mut due: Vec<(i64, Key)> = self
            .pending
            .iter()
            .filter(|(_, p)| p.timer.not_before_ms <= now)
            .map(|(key, p)| (p.timer.fire_at_ms, key.clone()))
            .collect();
        due.sort_by_key(|(fire_at_ms, _)| *fire_at_ms);
        for (_, key) in due {
            let Some(p) = self.pending.get_mut(&key) else {
                continue;
            };
            let account = self.hub.session_account(p.session_id());
            let reconnecting = p.timer.overdue
                && self
                    .hub
                    .session_runtime_reconciliation_pending(p.session_id());
            let account_fired = account
                .as_ref()
                .and_then(|account| self.hub.timer_fired_at(account));
            let at = Now::from_unix_ms(now);
            let due = p
                .timer
                .due(at, reconnecting, account_fired, self.overdue_gap_ms);
            if let Due::Wait { until_ms } = due {
                p.timer.not_before_ms = until_ms;
                continue;
            }
            let Some(p) = self.pending.remove(&key) else {
                continue;
            };
            if self.fire(p)
                && let Some(account) = account
            {
                self.hub.timer_fired(account, now);
            }
        }
    }

    /// Fire one timer. Returns whether it may have sent a prompt.
    fn fire(&mut self, p: Pending) -> bool {
        match p.action {
            Action::Wakeup {
                session_id: sid,
                generation,
                prompt,
            } => {
                // The Hub checks that this generation is still current, so a
                // stale timer never deletes or fires over a newer replacement
                // awaiting its ACK.
                let earlier = self
                    .fires
                    .get(&sid)
                    .copied()
                    .unwrap_or_else(|| self.hub.unattended_wakeups(&sid));
                // One that is only retired counts for nothing.
                let counted = schedule::unattended(earlier);
                let retired = || self.hub.wakes_itself(&sid).then_some(earlier);
                let Some(n) = counted.or_else(retired) else {
                    let n = earlier.saturating_add(1);
                    if self.hub.clear_persisted_wakeup_if_current(&sid, generation) {
                        tracing::warn!(
                            session = %sid, fires = n,
                            "scheduler: consecutive-wakeup cap hit; dropping (send a message to resume)",
                        );
                        self.fires.insert(sid, n);
                    }
                    return false;
                };
                // Own turn: idle → dispatch, busy → queue. The `__wake__`
                // cmid tags the echo as a "↻ scheduled wakeup" note.
                let fired = self.hub.fire_wakeup(&sid, generation, prompt);
                if fired {
                    tracing::info!(session = %sid, "scheduler: fired scheduled wakeup");
                    self.fires.insert(sid, n);
                }
                fired
            }
            Action::Draft {
                session_id: sid,
                draft_id,
            } => {
                // One-shot: activate the parked draft per its delivery.
                // Persistence is the draft itself, which the fire removes;
                // no runaway guard (a scheduled draft fires exactly once).
                tracing::info!(
                    session = %sid, draft = %draft_id,
                    "scheduler: firing scheduled draft",
                );
                self.hub
                    .fire_scheduled_draft_at(&sid, &draft_id, Some(p.timer.fire_at_ms));
                true
            }
        }
    }
}

/// The timers without their task and their clock, for a comparison with the
/// actors.
#[cfg(test)]
pub(crate) struct TimersForTest(Timers, mpsc::Receiver<ScheduleCmd>);

#[cfg(test)]
impl TimersForTest {
    pub(crate) fn new(hub: Hub) -> Self {
        let (tx, commands) = mpsc::channel(1_024);
        hub.set_scheduler_tx(tx);
        let timers = Timers {
            hub,
            overdue_gap_ms: 0,
            pending: HashMap::new(),
            fires: HashMap::new(),
        };
        Self(timers, commands)
    }

    pub(crate) fn hear(&mut self) {
        while let Ok(command) = self.1.try_recv() {
            self.0.apply(command);
        }
    }

    /// Whether a wakeup is armed, and how many came since the owner's last turn.
    pub(crate) fn wakeup(&mut self, session: &str) -> (bool, Option<u32>) {
        self.hear();
        let key = Key::Wakeup(session.to_owned());
        let fires = self.0.fires.get(session).copied();
        (self.0.pending.contains_key(&key), fires)
    }

    /// The time of the armed wakeup has come.
    pub(crate) fn wake(&mut self, session: &str) {
        self.hear();
        if let Some(armed) = self.0.pending.remove(&Key::Wakeup(session.to_owned())) {
            self.0.fire(armed);
        }
    }
}
