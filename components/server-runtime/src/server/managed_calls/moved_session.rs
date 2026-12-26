//! Calls, commands and watches of sessions that have moved into the ledger.
//! Their rows are still in the main Store, so each step here has two commits,
//! and either may be missing after a crash. The commands are those of
//! `matrix_session_rules::work`.
//!
//! No answer proves nothing: the caller changes nothing and comes back.

use anyhow::{Result, bail};
use cowboy::matrix_session_rules::work::{
    Answer, Command, LeaseState, Look, NoticeState, Refusal, Role, RoundState, Seen, Work, WorkKind,
};

use crate::store::{NoticeDeliveryState, Store};

pub mod follow;
pub mod project;

#[cfg(test)]
pub(in crate::server) mod tests;

/// How the Controller reaches the actors of sessions.
pub trait Desk {
    /// `None` for a command that the session has already taken.
    fn give(
        &self,
        session: &str,
        command: Command,
    ) -> impl Future<Output = Result<Option<Answer>>> + Send;
    fn look(&self, session: &str, items: Look) -> impl Future<Output = Result<Seen>> + Send;
}

/// What a session said about itself when it granted a lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grant {
    pub born_at_ms: i64,
    pub clear_generation: u64,
}

pub enum Recorded<T> {
    Yes(T),
    /// The Store refused, or an earlier request has a row of its own.
    No(T),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Admitted<T> {
    /// Recorded, and every session holds its lease: the work may start.
    Ready(T),
    /// Nothing is recorded under this work.
    NotRecorded(T),
    Refused {
        /// Which of the holders.
        holder: usize,
        reason: Refusal,
    },
    /// Recorded too late: a session has given the lease up. The row must end
    /// without starting anything.
    TooLate(T),
}

/// Lease, record, keep. The ID of `work` is new, so an attempt that fails before
/// the row exists is given up, and its leases end at the deadline at the latest.
///
/// An error of `record` may hide a row. It is left to [`keep`], which a start of
/// the Controller repeats for every row that has not started.
pub async fn admit<T>(
    desk: &impl Desk,
    work: &Work,
    holders: &[(&str, Role)],
    deadline_ms: i64,
    record: impl AsyncFnOnce(&[Grant]) -> Result<Recorded<T>>,
) -> Result<Admitted<T>> {
    let sessions: Vec<&str> = holders.iter().map(|(session, _)| *session).collect();
    let mut grants = Vec::with_capacity(holders.len());
    for (at, (session, role)) in holders.iter().enumerate() {
        let lease = Command::Lease {
            work: work.clone(),
            role: *role,
            deadline_ms,
        };
        let refused = match desk.give(session, lease).await {
            Ok(Some(Answer::Granted {
                born_at_ms,
                clear_generation,
            })) => {
                grants.push(Grant {
                    born_at_ms,
                    clear_generation,
                });
                continue;
            }
            Ok(Some(Answer::Refused { reason })) => Ok(Admitted::Refused { holder: at, reason }),
            Ok(other) => Err(unexpected("lease", other)),
            Err(error) => Err(error),
        };
        give_up(desk, work, &sessions[..=at]).await;
        return refused;
    }
    match record(&grants).await? {
        Recorded::No(row) => {
            give_up(desk, work, &sessions).await;
            Ok(Admitted::NotRecorded(row))
        }
        Recorded::Yes(row) => Ok(if keep(desk, work, &sessions).await? {
            Admitted::Ready(row)
        } else {
            Admitted::TooLate(row)
        }),
    }
}

/// Whether every session keeps its lease for a recorded work. Otherwise none
/// does afterwards, and the work must not start.
///
/// # Errors
/// When a session did not answer. The work must not start before a repeat has
/// said yes.
pub async fn keep(desk: &impl Desk, work: &Work, sessions: &[&str]) -> Result<bool> {
    for session in sessions {
        let kept = match desk
            .give(session, Command::Keep { work: work.clone() })
            .await?
        {
            Some(Answer::Kept) => true,
            // It has no lease, or never had one: that is an answer too.
            Some(
                Answer::Ended
                | Answer::Refused {
                    reason: Refusal::NoLease,
                },
            ) => false,
            None => match lease(desk, session, work).await? {
                LeaseState::Kept => true,
                LeaseState::Ended | LeaseState::Cleanup => false,
                state => bail!("a lease that was kept is {state:?}"),
            },
            other => return Err(unexpected("keep", other)),
        };
        if !kept {
            end(desk, work, sessions).await?;
            return Ok(false);
        }
    }
    Ok(true)
}

/// The work is over. Repeating it changes nothing.
pub async fn end(desk: &impl Desk, work: &Work, sessions: &[&str]) -> Result<()> {
    for session in sessions {
        match desk
            .give(session, Command::End { work: work.clone() })
            .await?
        {
            Some(Answer::Ended) | None => {}
            other => return Err(unexpected("end", other)),
        }
    }
    Ok(())
}

/// Before anything is recorded, a lease that cannot be ended now ends at its
/// deadline.
async fn give_up(desk: &impl Desk, work: &Work, sessions: &[&str]) {
    for session in sessions {
        if let Err(error) = end(desk, work, &[session]).await {
            tracing::debug!(%error, session, "a lease without work ends at its deadline");
        }
    }
}

async fn lease(desk: &impl Desk, session: &str, work: &Work) -> Result<LeaseState> {
    let items = Look {
        leases: vec![work.clone()],
        ..Look::default()
    };
    match desk.look(session, items).await?.leases[..] {
        [state] => Ok(state),
        ref states => bail!("asked for one lease, got {}", states.len()),
    }
}

/// How far a notice of a moved session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told {
    /// The session has it. Its transcript settles the row.
    Queued,
    /// The library holds the session. Ask again.
    Later,
    /// The row has ended: with an echo still to come, or without one for good.
    Over,
}

/// What the session's word means for the row of a notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    Open,
    /// The turn that could have used it is over; the rows decide.
    ByTranscript,
    Ended(NoticeDeliveryState, &'static str),
    NeverTaken,
}

#[must_use]
pub const fn settled(state: NoticeState) -> Settled {
    match state {
        NoticeState::Waiting | NoticeState::Sending | NoticeState::Sent { turn_over: false } => {
            Settled::Open
        }
        NoticeState::Sent { turn_over: true } => Settled::ByTranscript,
        NoticeState::Unconfirmed => {
            Settled::Ended(NoticeDeliveryState::Unknown, "dispatch_unconfirmed")
        }
        NoticeState::Dropped => Settled::Ended(NoticeDeliveryState::Consumed, "session_cleared"),
        NoticeState::Withdrawn => Settled::Ended(NoticeDeliveryState::Unknown, "withdrawn"),
        NoticeState::Unknown => Settled::NeverTaken,
    }
}

/// What the answer to a `Tell` says about the notice. `None`: the session has
/// not taken it, and the same command may be given again.
///
/// # Errors
/// When no session answers a `Tell` like this.
pub fn told(answer: Answer) -> Result<Option<NoticeState>> {
    Ok(Some(match answer {
        Answer::Queued => NoticeState::Waiting,
        Answer::Cleared => NoticeState::Dropped,
        // A deleted session has never taken it, or it would not refuse.
        Answer::Withdrawn
        | Answer::Refused {
            reason: Refusal::Deleted,
        } => NoticeState::Withdrawn,
        Answer::Refused {
            reason: Refusal::Reserved | Refusal::Full,
        } => return Ok(None),
        other => return Err(unexpected("tell", Some(other))),
    }))
}

/// Hand a waiting notice to its session, or settle the row by what the session
/// says. May be repeated at any time: the session queues it once and never sends
/// an unconfirmed one again.
pub async fn tell(
    desk: &impl Desk,
    store: &Store,
    session: &str,
    tell: Command,
    now_ms: i64,
) -> Result<Told> {
    let Command::Tell { notice, .. } = &tell else {
        bail!("only a notice can be told")
    };
    let notice = notice.clone();
    let mut state = notice_state(desk, session, &notice).await?;
    if state == NoticeState::Unknown {
        state = match desk.give(session, tell).await? {
            Some(answer) => match told(answer)? {
                Some(state) => state,
                None => return Ok(Told::Later),
            },
            None => notice_state(desk, session, &notice).await?,
        };
    }
    let end = match settled(state) {
        Settled::Open => return Ok(Told::Queued),
        Settled::ByTranscript => {
            store.settle_after_turn(session, &notice, now_ms).await?;
            return Ok(Told::Over);
        }
        Settled::Ended(state, reason) => (state, reason),
        Settled::NeverTaken => bail!("the session took {notice} and does not know it"),
    };
    if store
        .settle_told_notice(session, &notice, end, now_ms)
        .await?
    {
        // The session may have heard more in between. Then the older word is in the row.
        project::by_word(desk, store, session, &notice, now_ms).await?;
    }
    Ok(Told::Over)
}

/// Take a notice back, because its result was read or it is out of date. `false`
/// when the agent gets it or has it: the row then settles as usual.
pub async fn untell(
    desk: &impl Desk,
    store: &Store,
    session: &str,
    notice: &str,
    because: (NoticeDeliveryState, &str),
    now_ms: i64,
) -> Result<bool> {
    let command = Command::Untell {
        notice: notice.to_owned(),
    };
    let withdrawn = match desk.give(session, command).await? {
        Some(Answer::Withdrawn) => true,
        // A deleted session sends nothing more, but it may have sent this.
        Some(
            Answer::Late
            | Answer::Refused {
                reason: Refusal::Deleted,
            },
        ) => false,
        None => notice_state(desk, session, notice).await? == NoticeState::Withdrawn,
        other => return Err(unexpected("untell", other)),
    };
    if withdrawn {
        store
            .settle_told_notice(session, notice, because, now_ms)
            .await?;
    }
    Ok(withdrawn)
}

pub async fn notice_state(desk: &impl Desk, session: &str, notice: &str) -> Result<NoticeState> {
    let items = Look {
        notices: vec![notice.to_owned()],
        ..Look::default()
    };
    match desk.look(session, items).await?.notices[..] {
        [state] => Ok(state),
        ref states => bail!("asked for one notice, got {}", states.len()),
    }
}

/// How far the one prompt of a call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Round {
    Waiting,
    /// The library holds the child. Ask again.
    Later,
    /// The transcript has the rest, from this row on.
    Started {
        from_seq: u64,
    },
    /// Nobody knows whether the child has it, and nobody sends it again.
    Unconfirmed {
        from_seq: Option<u64>,
    },
    NeverStarted,
    Refused(Refusal),
}

/// Before the first prompt: the child holds the call too. That of an earlier call
/// was asked when this one was admitted, but a fresh one did not exist yet.
/// `Some`: it refuses. One that gave the lease up refuses the prompt itself.
pub async fn hold_child(
    desk: &impl Desk,
    child: &str,
    call: &str,
    deadline_ms: i64,
) -> Result<Option<Refusal>> {
    let work = Work {
        kind: WorkKind::Call,
        id: call.to_owned(),
    };
    let mut state = lease(desk, child, &work).await?;
    if state == LeaseState::Unknown {
        let ask = Command::Lease {
            work: work.clone(),
            role: Role::Participant,
            deadline_ms,
        };
        state = match desk.give(child, ask).await? {
            Some(Answer::Granted { .. }) => LeaseState::Granted,
            Some(Answer::Ended) => LeaseState::Ended,
            Some(Answer::Refused { reason }) => return Ok(Some(reason)),
            None => lease(desk, child, &work).await?,
            other => return Err(unexpected("lease", other)),
        };
    }
    if state == LeaseState::Granted {
        keep(desk, &work, &[child]).await?;
    }
    Ok(None)
}

/// Give the child its prompt if it never took it, and say how far it is. A
/// repeat after a crash gives the same prompt under the same ID, and only to a
/// child that does not know it.
pub async fn round(desk: &impl Desk, child: &str, call: &str, text: &str) -> Result<Round> {
    let mut state = round_state(desk, child, call).await?;
    if state == RoundState::Unknown {
        let command = Command::Round {
            call: call.to_owned(),
            text: text.to_owned(),
        };
        state = match desk.give(child, command).await? {
            Some(Answer::Taken) => RoundState::Waiting,
            Some(Answer::NeverStarted) => RoundState::NeverStarted,
            Some(Answer::Refused {
                reason: Refusal::Reserved,
            }) => return Ok(Round::Later),
            Some(Answer::Refused { reason }) => return Ok(Round::Refused(reason)),
            None => round_state(desk, child, call).await?,
            other => return Err(unexpected("round", other)),
        };
    }
    Ok(match state {
        RoundState::Waiting | RoundState::Sending => Round::Waiting,
        RoundState::Started { from_seq } => Round::Started { from_seq },
        RoundState::Unconfirmed { from_seq } => Round::Unconfirmed { from_seq },
        RoundState::NeverStarted => Round::NeverStarted,
        RoundState::Unknown => bail!("the child took the prompt of {call} and does not know it"),
    })
}

/// Take the prompt back. `true` only when it certainly never started.
pub async fn drop_round(desk: &impl Desk, child: &str, call: &str) -> Result<bool> {
    let command = Command::Drop {
        call: call.to_owned(),
    };
    match desk.give(child, command).await? {
        Some(Answer::NeverStarted) => Ok(true),
        // A deleted child starts nothing more, but it may have started this.
        Some(
            Answer::Late
            | Answer::Refused {
                reason: Refusal::Deleted,
            },
        ) => Ok(false),
        None => Ok(round_state(desk, child, call).await? == RoundState::NeverStarted),
        other => Err(unexpected("drop", other)),
    }
}

pub async fn round_state(desk: &impl Desk, child: &str, call: &str) -> Result<RoundState> {
    let items = Look {
        rounds: vec![call.to_owned()],
        ..Look::default()
    };
    match desk.look(child, items).await?.rounds[..] {
        [state] => Ok(state),
        ref states => bail!("asked for one prompt, got {}", states.len()),
    }
}

fn unexpected(command: &str, answer: Option<Answer>) -> anyhow::Error {
    anyhow::anyhow!("unexpected answer to {command}: {answer:?}")
}
