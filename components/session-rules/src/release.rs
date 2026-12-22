//! Which Provider release a session is pinned to, and when that may change.
//!
//! A release change is only ever a new pin: these rules start nothing. The
//! caller compares its own records and passes what it found.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{Never, Now, Outcome, Rules, Status};

/// What a session is bound to. A change prepared against one binding applies
/// only while the session still has exactly that binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding<'a> {
    pub provider: &'a str,
    pub account: &'a str,
    pub login: Option<u64>,
    pub version: &'a str,
    pub digest: &'a str,
    pub native_id: Option<&'a str>,
    pub machine: &'a str,
    pub cwd: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    NotDormant,
    Managed,
    ChangedBeforeRepin,
    RepinNeedsNativeSession,
    TurnRunning,
    ChangedBeforeReload,
    ReloadNeedsNativeSession,
    BackgroundWork,
    NamedAccount,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotDormant => "session is no longer dormant",
            Self::Managed => {
                "managed child sessions keep their Provider release until they are retired"
            }
            Self::ChangedBeforeRepin => "session changed while preparing to re-pin; try again",
            Self::RepinNeedsNativeSession => {
                "a saved native session is required to change Provider version"
            }
            Self::TurnRunning => {
                "wait for the current turn to finish before loading a new Provider version"
            }
            Self::ChangedBeforeReload => "session changed while preparing reload; try again",
            Self::ReloadNeedsNativeSession => {
                "a saved native session is required to reload a new Provider version"
            }
            Self::BackgroundWork => "session has background work in progress",
            Self::NamedAccount => {
                "named account release change requires a verified login transition"
            }
        })
    }
}

/// A named account changes its release only with a carry verified for exactly
/// this session, login and target.
pub const fn admit_change(
    named_account: bool,
    changes: bool,
    carried: bool,
) -> Result<(), Refusal> {
    if named_account && changes && !carried {
        return Err(Refusal::NamedAccount);
    }
    Ok(())
}

/// A session as a release change finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holder {
    pub status: Status,
    pub in_flight: bool,
    /// A managed child runs every round on the generation its call claimed.
    pub managed: bool,
    /// It still has the binding the change was prepared against.
    pub unchanged: bool,
    /// Its conversation, if it has one, can be resumed by another release.
    pub portable: bool,
}

/// Admit a new pin for a session without a worker. `rejected_launch` is set
/// when the move answers a launch that its Machine refused because the pinned
/// generation is gone: whether that refusal is still on record. A crashed
/// session then qualifies too, because nothing of it runs.
pub const fn admit_repin(holder: Holder, rejected_launch: Option<bool>) -> Result<(), Refusal> {
    let workerless = match rejected_launch {
        Some(noted) => noted && matches!(holder.status, Status::Exited | Status::Crashed),
        None => matches!(holder.status, Status::Exited),
    };
    if holder.in_flight || !workerless {
        return Err(Refusal::NotDormant);
    }
    if holder.managed {
        return Err(Refusal::Managed);
    }
    if !holder.unchanged {
        return Err(Refusal::ChangedBeforeRepin);
    }
    if !holder.portable {
        return Err(Refusal::RepinNeedsNativeSession);
    }
    Ok(())
}

/// Admit replacing a session's worker by one of another release. An
/// `automatic` reload must not cut off background work.
pub const fn admit_reload(
    holder: Holder,
    automatic: bool,
    worker_free: bool,
) -> Result<(), Refusal> {
    if holder.managed {
        return Err(Refusal::Managed);
    }
    if holder.in_flight || matches!(holder.status, Status::Busy | Status::Starting) {
        return Err(Refusal::TurnRunning);
    }
    if !holder.unchanged {
        return Err(Refusal::ChangedBeforeReload);
    }
    if !holder.portable {
        return Err(Refusal::ReloadNeedsNativeSession);
    }
    if automatic && !matches!(holder.status, Status::Exited) && !worker_free {
        return Err(Refusal::BackgroundWork);
    }
    Ok(())
}

/// Whether an unattended update that crashed a session still holds further
/// unattended updates to the same release.
#[must_use]
pub fn holds_updates(failed_at: Now, window: Duration, now: Now) -> bool {
    let window = i64::try_from(window.as_millis()).unwrap_or(i64::MAX);
    now.unix_ms().saturating_sub(failed_at.unix_ms()) < window
}

/// Recovering a session from a login failure once its Machine has a newer
/// login. Each failure is recovered at most once per login generation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The failure and the login being tried, until the worker is ready.
    pub attempt: Option<Recovery>,
    /// The last pair that led to a running worker.
    pub settled: Option<Recovery>,
}

/// The sequence of the crash and the login generation meant to cure it.
pub type Recovery = (u64, u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// `idle` says that the session still is what the caller examined and that
    /// nothing runs in it.
    Begin {
        recovery: Recovery,
        idle: bool,
    },
    StatusChanged {
        was: Status,
        status: Status,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Reserved,
    Recovered { recovery: Recovery },
}

pub struct AuthRecovery;

impl Rules for AuthRecovery {
    const FAMILY: &'static str = "auth_recovery";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Event;
    type Effect = Never;
    type Refusal = Never;

    fn decide(
        state: &State,
        command: Command,
        _now: Now,
    ) -> Result<Outcome<State, Event, Never>, Never> {
        let mut next = *state;
        let event = match command {
            Command::Begin { recovery, idle } if idle && state.settled != Some(recovery) => {
                next.attempt = Some(recovery);
                Some(Event::Reserved)
            }
            Command::Begin { .. }
            | Command::StatusChanged {
                status: Status::Starting,
                ..
            } => None,
            Command::StatusChanged { was, status } => {
                let ready =
                    was == Status::Starting && matches!(status, Status::Running | Status::Busy);
                let recovery = next.attempt.take().filter(|_| ready);
                next.settled = recovery.or(state.settled);
                recovery.map(|recovery| Event::Recovered { recovery })
            }
        };
        let mut outcome = Outcome::new(next);
        outcome.events.extend(event);
        Ok(outcome)
    }
}
