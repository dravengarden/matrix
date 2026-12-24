//! A scheduled draft whose time has come. Its wake is a commit, so it is not
//! lost; one that comes late waits its turn among those of its account.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Reply, SessionActor, State};
use crate::{actor_runtime::Decision, matrix_session_rules::schedule};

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
        let Some(hub) = self.hub.as_ref().filter(|_| scheduled) else {
            return Ok(None);
        };
        // Set too late, or this process was not there at its time.
        let late = due.late || due.at_ms <= self.started_ms;
        Ok(match hub.actor_timer(id, due.at_ms, late, now_ms) {
            schedule::Due::Fire => None,
            schedule::Due::Wait { until_ms } => {
                let again = Due {
                    late,
                    ..due.clone()
                };
                let (events, sent) = (Vec::new(), None);
                let mut wait = Decision::keep(Reply::Done { events, sent });
                wait.wakes = vec![(until_ms, serde_json::to_value(again)?)];
                Some(wait)
            }
        })
    }
}
