//! What works for the session, or for others with its help. Such work keeps it out
//! of the Trash and from being purged.
//!
//! Only open leases are in the state. An ended one is a row that the caller keeps
//! until the session is purged ([`Effect::Lease`]), so the state does not grow.

use serde::{Deserialize, Serialize};

use super::super::work::{self, LeaseState, Role, Work};
use super::{Effect, Event, Refusal, State, Turn};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub work: Work,
    pub role: Role,
    pub stage: Stage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Stage {
    /// The work may not be recorded anywhere yet.
    Granted {
        deadline_ms: i64,
    },
    Kept,
    Cleanup,
}

impl Stage {
    const fn state(self) -> LeaseState {
        match self {
            Self::Granted { .. } => LeaseState::Granted,
            Self::Kept => LeaseState::Kept,
            Self::Cleanup => LeaseState::Cleanup,
        }
    }
}

/// What the other side wants of a lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Ask {
    Grant {
        role: Role,
        deadline_ms: i64,
    },
    Keep,
    Cleanup,
    End,
    /// The wake for the deadline of a grant.
    Due,
}

impl State {
    /// Whether work is running or about to: the session stays out of the Trash.
    #[must_use]
    pub fn has_work(&self) -> bool {
        self.leases.iter().any(|one| one.stage != Stage::Cleanup)
    }

    /// Whether something still has to be done before the session may be purged.
    #[must_use]
    pub const fn has_leases(&self) -> bool {
        !self.leases.is_empty()
    }
}

impl Turn<'_> {
    /// `stored` is what the caller's row says, for work without an open lease.
    pub(super) fn lease(
        &mut self,
        work: Work,
        ask: Ask,
        stored: LeaseState,
    ) -> Result<(), Refusal> {
        let now = self.now.unix_ms();
        let open = self.s.leases.iter().find(|lease| lease.work == work);
        // The wake for the deadline may come late, and nothing may start by then.
        let open = open.map(|lease| match lease.stage {
            Stage::Granted { deadline_ms } if deadline_ms <= now => (lease.role, None),
            stage => (lease.role, Some(stage)),
        });
        let to = match (ask, open) {
            (Ask::Due, None | Some((_, Some(_)))) => return Ok(()),
            (Ask::End, _) | (_, Some((_, None))) => None,
            (Ask::Cleanup, Some(_)) => Some(Stage::Cleanup),
            (Ask::Keep, Some((_, Some(Stage::Granted { .. })))) => Some(Stage::Kept),
            (Ask::Grant { .. } | Ask::Keep, Some((_, stage))) => stage,
            // An end that came first counts, and an ended lease never opens again.
            (_, None) if stored == LeaseState::Ended => None,
            (Ask::Grant { deadline_ms, .. }, None) => {
                self.takes_work()?;
                (deadline_ms > now).then_some(Stage::Granted { deadline_ms })
            }
            (Ask::Keep | Ask::Cleanup, None) => {
                return Err(Refusal::Work(work::Refusal::NoLease));
            }
        };
        let role = match (open, ask) {
            (Some((role, _)), _) | (None, Ask::Grant { role, .. }) => Some(role),
            (None, _) => None,
        };
        self.set_lease(work, role, to, stored);
        Ok(())
    }

    fn set_lease(&mut self, work: Work, role: Option<Role>, to: Option<Stage>, stored: LeaseState) {
        let state = to.map_or(LeaseState::Ended, Stage::state);
        let at = self.s.leases.iter().position(|lease| lease.work == work);
        let was = at.map_or(stored, |at| self.s.leases[at].stage.state());
        self.events.push(Event::Lease {
            work: work.clone(),
            state,
        });
        if was == state {
            return;
        }
        match (at, to, role) {
            (Some(at), Some(stage), _) => self.s.leases[at].stage = stage,
            (Some(at), None, _) => {
                self.s.leases.remove(at);
            }
            (None, Some(stage), Some(role)) => {
                let work = work.clone();
                self.s.leases.push(Lease { work, role, stage });
            }
            (None, ..) => {}
        }
        if let Some(Stage::Granted { deadline_ms }) = to {
            self.effects.push(Effect::WakeLease {
                work: work.clone(),
                at_ms: deadline_ms,
            });
        }
        self.effects.push(Effect::Lease { work, state });
    }

    /// Whether the session takes something new to work on.
    pub(super) const fn takes_work(&self) -> Result<(), Refusal> {
        let refusal = if self.s.trash.closing {
            work::Refusal::Closing
        } else if self.s.trash.trashed.is_some() {
            work::Refusal::Trashed
        } else if self.s.trash.moving || self.s.reserved_by.is_some() {
            work::Refusal::Reserved
        } else {
            return Ok(());
        };
        Err(Refusal::Work(refusal))
    }
}
