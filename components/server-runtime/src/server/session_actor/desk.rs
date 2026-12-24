//! How the Controller asks the actor of a session for work whose rows are still
//! in the main Store.
use anyhow::Result;
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;

use super::{Command, Refused, Reply, commands::Commands, inbox, operation};
use crate::{
    actor_runtime::ActorPackExecutor,
    core::ActorFacts,
    matrix_session_rules::{
        session::{NoticeRow, Refusal},
        work::{Answer, Command as ToSession, Look, NoticeState, RoundState, Seen},
    },
    server::managed_calls::moved_session::Desk,
};

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> Desk for Commands<B, E> {
    async fn give(&self, session: &str, command: ToSession) -> Result<Option<Answer>> {
        let own = operation(session, "");
        let op = command.operation_id(session);
        let op = op.strip_prefix(&own).unwrap_or(&op);
        let ActorFacts {
            open,
            unread,
            context,
        } = self.hub.actor_facts(session);
        let command = Command::Work {
            command,
            open,
            unread,
            context,
        };
        match self.once(session, op, &command).await {
            Ok(Some(Reply::Worked { answer })) => Ok(answer),
            Ok(None) => Ok(None),
            Ok(other) => anyhow::bail!("no answer to work: {other:?}"),
            Err(error) => match error.downcast_ref() {
                Some(Refused(Refusal::Work(reason))) => {
                    Ok(Some(Answer::Refused { reason: *reason }))
                }
                _ => Err(error),
            },
        }
    }

    async fn look(&self, session: &str, items: Look) -> Result<Seen> {
        self.host.ledger().read(|db| {
            let lease = |work| inbox::lease(db, session, work);
            let notice = |id: &String| {
                let row = inbox::notice(db, session, id)?;
                Ok(row.map_or(NoticeState::Unknown, |row| row.state))
            };
            let round = |call: &String| {
                let row = inbox::notice(db, session, &inbox::round(call))?;
                Ok(row.map_or(RoundState::Unknown, NoticeRow::round))
            };
            Ok(Seen {
                leases: items.leases.iter().map(lease).collect::<Result<_>>()?,
                notices: items.notices.iter().map(notice).collect::<Result<_>>()?,
                rounds: items.rounds.iter().map(round).collect::<Result<_>>()?,
            })
        })
    }
}
