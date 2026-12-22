//! The native context a session's agent holds: how large it is, whether that
//! reading still counts, where it began, and when an idle worker may be put
//! to sleep to renew it.

mod hibernation;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Never, Now, Outcome, Rules};
pub use hibernation::{Busyness, Idleness, Refusal, admit_dispatch, admit_idle};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub usage: Option<Reading>,
    pub compaction: Compaction,
    pub evidence: Option<UsageEvidence>,
}

/// The agent's last report of its context size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub used: u64,
    pub size: u64,
    /// The report itself; null for bare counters a reconnecting worker repeats.
    #[serde(default)]
    pub raw: Value,
    #[serde(default)]
    pub observed_at_ms: i64,
    /// When a compaction completed that this reading predates. The counters
    /// are history then: the compacted context's size is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacted_at_ms: Option<i64>,
}

/// A reading tied to the native context that produced it. A restored reading
/// cannot prove which context it measured, so it leaves no evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageEvidence {
    pub context: NativeContext,
    pub used: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeContext {
    pub native_id: String,
    pub provider_generation: String,
}

/// Whether the agent reported usage while the current compaction ran. A
/// Provider that measures the compacted context (Codex recomputes it before
/// the compaction's completion, Claude Code reports the retained tokens at
/// its boundary) needs nothing more; one that reports nothing (`agy` runs
/// `/compact` as an ordinary prompt) leaves its pre-compaction reading, which
/// the completion then marks as history. A restart in the middle only marks a
/// reading stale that a later report replaces.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Compaction {
    #[default]
    Idle,
    Running {
        reported: bool,
    },
    /// Reports during this compaction measure the history being summarized:
    /// Antigravity's proxy synthesizes it (`agy-compact-` ids) around an
    /// ordinary prompt, and a proxy before `cowboy-antigravity-acp` 1.0.25
    /// still relays that prompt's usage. Such a report is still the current
    /// reading until the compaction completes, so it applies; it only never
    /// counts as a report of the compacted context.
    Unmeasured,
    /// The last one completed. Its completion may be reported again.
    Completed {
        id: String,
    },
}

impl Compaction {
    #[must_use]
    pub const fn in_progress(&self) -> bool {
        matches!(self, Self::Running { .. } | Self::Unmeasured)
    }
}

/// Agents mint an id per compaction. A longer one is not remembered.
const MAX_COMPACTION_ID_BYTES: usize = 128;

/// The id prefix of a compaction Antigravity's proxy synthesizes.
const PROMPT_COMPACTION_PREFIX: &str = "agy-compact-";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    CompactionStarted {
        unmeasured: bool,
    },
    CompactionCompleted {
        id: Option<String>,
    },
    /// The compaction failed or was cancelled, or the turn ended.
    CompactionEnded,
    Report {
        reading: Reading,
        /// The context now running, when it is fully identified.
        context: Option<NativeContext>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The model just worked, independent of tool progress.
    ModelActive,
    ReadingChanged,
}

impl Command {
    /// A session update, when it moves a compaction along.
    #[must_use]
    pub fn from_update(update: &Value) -> Option<Self> {
        if update["sessionUpdate"] != "compaction_update" {
            return None;
        }
        Some(match update["status"].as_str()? {
            "in_progress" => Self::CompactionStarted {
                unmeasured: update["compactionId"]
                    .as_str()
                    .is_some_and(|id| id.starts_with(PROMPT_COMPACTION_PREFIX)),
            },
            "completed" => Self::CompactionCompleted {
                id: update["compactionId"].as_str().map(str::to_owned),
            },
            _ => Self::CompactionEnded,
        })
    }
}

impl State {
    /// The used tokens, when they were measured in exactly `context`. A real
    /// zero counts.
    #[must_use]
    pub fn verified_usage(&self, context: &NativeContext) -> Option<u64> {
        self.evidence
            .as_ref()
            .filter(|evidence| evidence.context == *context)
            .map(|evidence| evidence.used)
    }

    fn complete_compaction(&mut self, id: Option<String>, now: Now) -> bool {
        // A repeated completion is no second compaction: that one has its own
        // id, or at least a start.
        if let (Compaction::Completed { id: last }, Some(id)) = (&self.compaction, &id)
            && last == id
        {
            return false;
        }
        let measured = self.compaction == (Compaction::Running { reported: true });
        self.compaction = id
            .filter(|id| id.len() <= MAX_COMPACTION_ID_BYTES)
            .map_or(Compaction::Idle, |id| Compaction::Completed { id });
        match &mut self.usage {
            Some(reading) if !measured && reading.compacted_at_ms.is_none() => {
                reading.compacted_at_ms = Some(now.unix_ms());
                self.evidence = None;
                true
            }
            _ => false,
        }
    }

    /// Take over a report. Returns whether the reading changed.
    ///
    /// A `0`/`0` report carries no observation: a freshly launched worker
    /// seeds its snapshot that way before the agent reports anything. Applying
    /// it after a resume would erase the resumed context's real size. Only
    /// Clear and renewal, which discard the native context, reset the reading.
    fn report(&mut self, mut reading: Reading, context: Option<NativeContext>) -> (bool, bool) {
        if reading.used == 0 && reading.size == 0 {
            return (false, false);
        }
        let counters = |reading: &Reading| (reading.used, reading.size);
        let same_counters =
            (self.usage.as_ref()).is_some_and(|stored| counters(stored) == counters(&reading));
        // Per-model accounting republished onto the last reading keeps that
        // reading's observation time: it measures nothing new, so it keeps a
        // stale mark and proves no report during a compaction.
        let republished = same_counters
            && self.usage.as_ref().is_some_and(|stored| {
                stored.observed_at_ms != 0 && stored.observed_at_ms == reading.observed_at_ms
            });
        // Bare counters (a worker reconnecting) repeat what the worker last
        // saw, not a measurement of the compacted context; only a live report
        // replaces a stale one.
        let fresh = !reading.raw.is_null() && !republished;
        if fresh && let Compaction::Running { reported } = &mut self.compaction {
            *reported = true;
        }
        let stale_mark = (self.usage.as_ref()).and_then(|stored| stored.compacted_at_ms);
        if !fresh && stale_mark.is_some() {
            if !republished {
                return (fresh, false);
            }
            reading.compacted_at_ms = stale_mark;
        }
        if !republished
            && reading.size > 0
            && let Some(context) = context
        {
            self.evidence = Some(UsageEvidence {
                context,
                used: reading.used,
            });
        }
        // Bare counters repeating the stored ones are no newer observation;
        // replacing the reading would drop its Provider fields.
        if (reading.raw.is_null() && same_counters) || self.usage.as_ref() == Some(&reading) {
            return (fresh, false);
        }
        self.usage = Some(reading);
        (fresh, true)
    }
}

pub struct ContextUsage;

impl Rules for ContextUsage {
    const FAMILY: &'static str = "context_usage";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Event;
    type Effect = Never;
    type Refusal = Never;

    fn decide(
        state: &State,
        command: Command,
        now: Now,
    ) -> Result<Outcome<State, Event, Never>, Never> {
        let mut next = state.clone();
        let (active, changed) = match command {
            Command::CompactionStarted { unmeasured } => {
                next.compaction = if unmeasured {
                    Compaction::Unmeasured
                } else {
                    Compaction::Running { reported: false }
                };
                (false, false)
            }
            Command::CompactionEnded => {
                if next.compaction.in_progress() {
                    next.compaction = Compaction::Idle;
                }
                (false, false)
            }
            Command::CompactionCompleted { id } => (false, next.complete_compaction(id, now)),
            Command::Report { reading, context } => next.report(reading, context),
        };
        let mut outcome = Outcome::new(next);
        outcome.events.extend(active.then_some(Event::ModelActive));
        outcome
            .events
            .extend(changed.then_some(Event::ReadingChanged));
        Ok(outcome)
    }
}

/// Where the current native context began in the session's history.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Boundary {
    /// Only part of the history is held, and no boundary is in it.
    #[default]
    Unknown,
    /// The sequence a renewal cut at, or `None` when the context reaches back
    /// to a Clear or to the session's beginning.
    Known(Option<u64>),
}

impl Boundary {
    /// Whether the context began at the renewal that cut at `boundary`.
    #[must_use]
    pub fn matches(self, boundary: u64) -> Option<bool> {
        match self {
            Self::Unknown => None,
            Self::Known(committed) => Some(committed == Some(boundary)),
        }
    }

    /// Fill an unknown boundary from storage. One that arrived during the
    /// lookup is newer and wins.
    #[must_use]
    pub const fn or_stored(self, committed: Option<u64>) -> Self {
        match self {
            Self::Unknown => Self::Known(committed),
            known @ Self::Known(_) => known,
        }
    }

    /// The context's generation: the renewal it began at, or zero.
    #[must_use]
    pub fn generation(self) -> Option<u64> {
        match self {
            Self::Unknown => None,
            Self::Known(boundary) => Some(boundary.unwrap_or(0)),
        }
    }
}
