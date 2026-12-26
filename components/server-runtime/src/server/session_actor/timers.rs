//! A scheduled draft whose time has come. Its wake is a commit, so it is not
//! lost; one that comes late waits its turn among those of its account.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Reply, SessionActor, State};
use crate::{
    actor_runtime::Decision, agent_model::WAKEUP_PREFIX, core::WORKERS_BACK_MS,
    matrix_session_rules::schedule,
};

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

/// Estimate the first free turn in schedule order. Import arms equal times
/// in draft order followed by the agent wakeup. A deferred draft has already
/// taken its turn, and a wakeup takes none when the agent `wakes_itself`. This is
/// only a retry time: the Hub checks again on delivery.
fn retry_at(
    state: &State,
    wakes_itself: bool,
    (at_ms, position): (i64, Option<usize>),
    until_ms: i64,
) -> i64 {
    let position = position.unwrap_or(state.drafts.len());
    let ahead = state
        .drafts
        .iter()
        .enumerate()
        .filter(|(i, draft)| {
            draft
                .schedule
                .as_ref()
                .is_some_and(|at| (at.at_ms, *i) < (at_ms, position))
                && !state.deferred.contains(&draft.id)
        })
        .count();
    let wakeup_first = !wakes_itself
        && state.wakeup.as_ref().is_some_and(|held| held.at_ms < at_ms)
        && schedule::unattended(state.unattended).is_some();
    let turns = i64::try_from(ahead)
        .unwrap_or(i64::MAX)
        .saturating_add(i64::from(wakeup_first));
    until_ms.saturating_add(turns.saturating_mul(schedule::OVERDUE_GAP_MS))
}

/// Nothing now, but this wake again.
fn later(until_ms: i64, due: Value) -> Decision<Value, Reply> {
    let (events, sent) = (Vec::new(), None);
    let mut wait = Decision::keep(Reply::Done { events, sent });
    wait.wakes = vec![(until_ms, due)];
    wait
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
        let position = state.drafts.iter().position(|draft| {
            let at_ms = draft.schedule.as_ref().map(|at| at.at_ms);
            draft.id == due.draft && at_ms == Some(due.at_ms)
        });
        let wakes_itself = self.hub.as_ref().is_some_and(|hub| hub.wakes_itself(id));
        self.turn_of(
            id,
            now_ms,
            (due.at_ms, due.late),
            position.is_some(),
            |late, until_ms| {
                let until_ms = retry_at(state, wakes_itself, (due.at_ms, position), until_ms);
                let due = due.clone();
                Ok((until_ms, serde_json::to_value(Due { late, ..due })?))
            },
        )
    }

    pub(super) fn wakeup_waits(
        &self,
        id: &str,
        now_ms: i64,
        due: &WakeupDue,
        state: &State,
    ) -> Result<Option<Decision<Value, Reply>>> {
        let held = state.wakeup.as_ref();
        let held = held.is_some_and(|held| held.id == due.wakeup && held.at_ms == due.at_ms);
        // One that will not be sent takes no turn either.
        if held && let Some(hub) = self.hub.as_ref().filter(|hub| hub.wakes_itself(id)) {
            let known_at_ms = self.started_ms + WORKERS_BACK_MS;
            let starts = (now_ms < known_at_ms).then_some(known_at_ms);
            let away = || hub.actor_awaits_machine(id, due.at_ms, now_ms);
            let Some(until_ms) = starts.or_else(away) else {
                return Ok(None);
            };
            return Ok(Some(later(until_ms, serde_json::to_value(due)?)));
        }
        let leaves =
            held && !state.trash.refuses_work() && schedule::unattended(state.unattended).is_some();
        self.turn_of(
            id,
            now_ms,
            (due.at_ms, due.late),
            leaves,
            |late, until_ms| {
                let until_ms = retry_at(state, false, (due.at_ms, None), until_ms);
                let due = due.clone();
                Ok((until_ms, serde_json::to_value(WakeupDue { late, ..due })?))
            },
        )
    }

    fn turn_of(
        &self,
        id: &str,
        now_ms: i64,
        (at_ms, late): (i64, bool),
        leaves: bool,
        again: impl FnOnce(bool, i64) -> Result<(i64, Value)>,
    ) -> Result<Option<Decision<Value, Reply>>> {
        let Some(hub) = self.hub.as_ref().filter(|_| leaves) else {
            return Ok(None);
        };
        // Set too late, or this process was not there at its time.
        let late = late || at_ms <= self.started_ms;
        Ok(match hub.actor_timer(id, at_ms, late, now_ms) {
            schedule::Due::Fire => None,
            schedule::Due::Wait { until_ms } => {
                let (until_ms, due) = again(late, until_ms)?;
                Some(later(until_ms, due))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::{
        actor_ledger::{DEFAULT_WAL_CAP_FRAMES, HomeWriter, LocalCas, RecoveryEvidence, Startup},
        core::{Hub, SessionOrigin, SessionRegistration},
        matrix_session_rules::{
            Now, Rules as _, Status,
            session::{Command, Context, Delivery, Facts, Input, Item, Kind, Schedule, Session},
        },
        provider_account::ProviderAccountId,
    };

    fn actor(cas: &LocalCas, provider: &str, started_ms: i64) -> SessionActor {
        let hub = Hub::new();
        let id = "session";
        hub.create_session(SessionRegistration {
            id: id.into(),
            provider: provider.into(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "machine".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".into(),
            title: id.into(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some("owner".into()),
            owner_username: None,
        });
        SessionActor {
            started_ms,
            ..SessionActor::new(cas.clone()).shown_in(hub)
        }
    }

    fn draft(id: &str, at_ms: i64) -> Item {
        Item {
            id: id.into(),
            cmid: None,
            kind: Kind::Prompt,
            origin: None,
            by: None,
            request: None,
            schedule: Some(Schedule {
                at_ms,
                delivery: Delivery::Queue,
                by: None,
            }),
        }
    }

    /// A draft leaves as if a wakeup that nobody sends were not there. Its
    /// account still waits after the timer that has just fired.
    #[tokio::test]
    async fn a_draft_waits_for_no_wakeup_that_is_not_sent() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let writer = HomeWriter::open(
            dir.path(),
            10,
            DEFAULT_WAL_CAP_FRAMES,
            Startup::Live,
            RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            },
        )?;
        let now = 100_000;
        for (provider, turns) in [("claude-code", 1), ("codex", 2)] {
            let session = actor(writer.cas(), provider, now);
            let hub = session.hub.as_ref().unwrap();
            hub.timer_fired(hub.session_account("session").unwrap(), now);
            let mut state = State::new(Default::default(), Status::Running);
            state.wakeup = Some(crate::matrix_session_rules::session::Wakeup {
                id: "w".into(),
                at_ms: 1,
            });
            state.drafts.push(draft("d", 2));
            let due = Due {
                draft: "d".into(),
                at_ms: 2,
                generation: 1,
                late: true,
            };
            let wait = session.waits_its_turn("session", now, &due, &state)?;
            let wakes = wait.expect("another timer has just fired").wakes;
            let until: Vec<_> = wakes.iter().map(|(until, _)| *until).collect();
            assert_eq!(
                until,
                [now + turns * schedule::OVERDUE_GAP_MS],
                "{provider}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn forty_overdue_drafts_take_linear_wakes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let writer = HomeWriter::open(
            dir.path(),
            10,
            DEFAULT_WAL_CAP_FRAMES,
            Startup::Live,
            RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            },
        )?;
        for interrupted in [false, true] {
            let mut now = 100;
            let mut session = actor(writer.cas(), "codex", now);
            let mut state = State::new(Default::default(), Status::Running);
            let mut pending = BTreeMap::new();
            for i in 0..40 {
                let id = i.to_string();
                let at_ms = i / 2;
                state.drafts.push(draft(&id, at_ms));
                // Old wakes can lack the late flag.
                let payload = serde_json::json!({"draft": id, "generation": 1, "at_ms": at_ms});
                pending.insert((at_ms, i), payload);
            }
            state.drafts.reverse();
            for pair in state.drafts.chunks_mut(2) {
                pair.reverse();
            }
            let mut added = 0;
            let mut last = None;
            while let Some(((at, _), payload)) = pending.pop_first() {
                now = now.max(at);
                let due: Due = serde_json::from_value(payload)?;
                if let Some(wait) = session.waits_its_turn("session", now, &due, &state)? {
                    for (until, payload) in wait.wakes {
                        assert!(until > now);
                        added += 1;
                        pending.insert((until, 40 + added), payload);
                    }
                    continue;
                }
                let facts = Facts {
                    open: false,
                    unread: false,
                    context: Context::Open,
                    known: vec![],
                    prompts_held: false,
                };
                let command = Command::DraftDue {
                    id: due.draft,
                    at_ms: Some(due.at_ms),
                };
                let input = Input { facts, command };
                let before = state.queue.len();
                state = Session::decide(&state, input, Now::from_unix_ms(now))
                    .unwrap()
                    .state;
                if state.queue.len() == before {
                    continue;
                }
                if let Some(previous) = last {
                    assert!(now - previous >= 15_000);
                }
                last = Some(now);
                if interrupted && state.queue.len() == 20 {
                    state.drafts.retain(|draft| draft.id != "27");
                    state = serde_json::from_value(serde_json::to_value(state)?)?;
                    session = actor(writer.cas(), "codex", now);
                }
            }
            let expected = (0..40)
                .filter(|i| !interrupted || *i != 27)
                .map(|i| i.to_string())
                .collect::<Vec<_>>();
            assert_eq!(
                state
                    .queue
                    .into_iter()
                    .map(|item| item.id)
                    .collect::<Vec<_>>(),
                expected
            );
            assert!(added <= 120, "{added} extra wakes");
        }
        Ok(())
    }
}
