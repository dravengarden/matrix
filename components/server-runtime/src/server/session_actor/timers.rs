//! A scheduled draft whose time has come. Its wake is a commit, so it is not
//! lost; one that comes late waits its turn among those of its account.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Reply, SessionActor, State};
use crate::{actor_runtime::Decision, agent_model::WAKEUP_PREFIX, matrix_session_rules::schedule};

/// The payload of a wake.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Due {
    pub draft: String,
    /// The time that the draft is scheduled for, also when the wake waits.
    pub at_ms: i64,
    pub generation: u64,
    /// Its time had passed when it was set, so it may be one of many.
    #[serde(default)]
    pub late: bool,
}

/// The same for the wakeup that the agent asked for.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct WakeupDue {
    /// The item that it becomes.
    pub wakeup: String,
    pub at_ms: i64,
    pub generation: u64,
    #[serde(default)]
    pub late: bool,
}

/// The message ID of the prompt that a wakeup becomes, as in the Hub.
pub(super) fn wakeup_cmid(session: &str, at_ms: i64) -> String {
    format!("{WAKEUP_PREFIX}{session}-{at_ms}")
}

impl SessionActor {
    /// The same wake for later, if it must wait its turn. A wake whose draft is
    /// gone or was scheduled anew takes no turn.
    pub(super) fn waits_its_turn(
        &self,
        id: &str,
        now_ms: i64,
        due: &Due,
        state: &State,
    ) -> Result<Option<Decision<Value, Reply>>> {
        let scheduled = state.drafts.iter().any(|draft| {
            let at_ms = draft.schedule.as_ref().map(|at| at.at_ms);
            draft.id == due.draft && at_ms == Some(due.at_ms)
        });
        self.turn_of(id, now_ms, (due.at_ms, due.late), scheduled, |late| {
            let due = due.clone();
            Ok(serde_json::to_value(Due { late, ..due })?)
        })
    }

    pub(super) fn wakeup_waits(
        &self,
        id: &str,
        now_ms: i64,
        due: &WakeupDue,
        state: &State,
    ) -> Result<Option<Decision<Value, Reply>>> {
        let held = state.wakeup.as_ref();
        // One that will not be sent takes no turn either.
        let leaves = held.is_some_and(|held| held.id == due.wakeup && held.at_ms == due.at_ms)
            && !state.trash.refuses_work()
            && schedule::unattended(state.unattended).is_some();
        self.turn_of(id, now_ms, (due.at_ms, due.late), leaves, |late| {
            let due = due.clone();
            Ok(serde_json::to_value(WakeupDue { late, ..due })?)
        })
    }

    fn turn_of(
        &self,
        id: &str,
        now_ms: i64,
        (at_ms, late): (i64, bool),
        leaves: bool,
        again: impl Fn(bool) -> Result<Value>,
    ) -> Result<Option<Decision<Value, Reply>>> {
        let Some(hub) = self.hub.as_ref().filter(|_| leaves) else {
            return Ok(None);
        };
        // Set too late, or this process was not there at its time.
        let late = late || at_ms <= self.started_ms;
        Ok(match hub.actor_timer(id, at_ms, late, now_ms) {
            schedule::Due::Fire => None,
            schedule::Due::Wait { until_ms } => {
                let (events, sent) = (Vec::new(), None);
                let mut wait = Decision::keep(Reply::Done { events, sent });
                wait.wakes = vec![(until_ms, again(late)?)];
                Some(wait)
            }
        })
    }
}
