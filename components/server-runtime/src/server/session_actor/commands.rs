//! Brings what clients ask of a session's queue to its actor.
use std::sync::Arc;

use anyhow::Result;
use futures::future::BoxFuture;
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;

use super::{Command, Refused, Reply, Text, asked, give, queue::now_ms};
use crate::{
    actor_runtime::{ActorPackExecutor, ActorRuntimeHost},
    core::{ActorFacts, Hub},
    server::actor_commands::{ActorCommand, ActorCommands, Answer},
};

/// What the ledger says when it knows the operation with another input.
const CONFLICT: &str = "operation conflict";

pub struct Commands<B, E> {
    host: Arc<ActorRuntimeHost<B, E>>,
    scope: String,
    hub: Hub,
    /// The next tries that fail, before or after the ledger has the command.
    #[cfg(test)]
    pub faults: parking_lot::Mutex<std::collections::VecDeque<Fault>>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Before,
    After,
    /// And nobody can read the ledger then.
    Gone,
}

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> Commands<B, E> {
    #[must_use]
    pub fn new(host: Arc<ActorRuntimeHost<B, E>>, scope: String, hub: Hub) -> Self {
        Self {
            host,
            scope,
            hub,
            #[cfg(test)]
            faults: parking_lot::Mutex::default(),
        }
    }

    async fn once(&self, session: &str, op: &str, command: &Command) -> Result<Option<Reply>> {
        #[cfg(test)]
        let fault = self.faults.lock().pop_front();
        #[cfg(test)]
        anyhow::ensure!(
            matches!(fault, None | Some(Fault::After)),
            "the ledger failed"
        );
        let reply = asked(&self.host, &self.scope, session, (op, now_ms()), command).await;
        #[cfg(test)]
        anyhow::ensure!(fault.is_none(), "the ledger failed");
        reply
    }

    /// What was committed without a word to the readers of the Hub.
    async fn show(&self, session: &str) {
        let op = format!("show/{}", uuid::Uuid::new_v4().simple());
        let shown = give(
            &self.host,
            &self.scope,
            session,
            (&op, now_ms()),
            &Command::Show,
        );
        if let Err(error) = shown.await {
            tracing::error!(session, %error, "clients may see an old queue");
        }
    }

    fn taken(&self, session: &str, op: &str) -> Result<bool> {
        #[cfg(test)]
        anyhow::ensure!(self.faults.lock().is_empty(), "the ledger is gone");
        let op = super::operation(session, op);
        self.host.ledger().read(|db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM seen_ops WHERE owner_scope=?1 AND op_id=?2)",
                [&self.scope, &op],
                |row| row.get(0),
            )?)
        })
    }

    async fn ask(&self, command: ActorCommand) -> Answer {
        let ActorCommand {
            session,
            op,
            rule,
            text,
            request,
            again,
        } = command;
        let ActorFacts {
            open,
            unread,
            context,
        } = self.hub.actor_facts(&session);
        let command = Command::Decide {
            rule,
            open,
            unread,
            context,
            text: text.map(|(text, content)| Text { text, content }),
            request,
            again,
        };
        // The same operation has one effect, so a second try is safe.
        for _ in 0..2 {
            match self.once(&session, &op, &command).await {
                Ok(Some(Reply::Done { events, sent })) => {
                    let sent = sent.is_some();
                    return Answer::Done { events, sent };
                }
                Ok(Some(Reply::Repeated { waiting })) => {
                    let waiting = Some(waiting);
                    return Answer::Repeated { waiting };
                }
                Ok(None) => return self.repeated(&session).await,
                Err(error) => {
                    if let Some(Refused(refusal)) = error.downcast_ref() {
                        return Answer::Refused(*refusal);
                    }
                    // A client that repeats a command sees other facts by then.
                    if error.to_string() == CONFLICT {
                        return self.repeated(&session).await;
                    }
                    tracing::warn!(session, op, %error, "a session actor takes no command");
                }
            }
        }
        match self.taken(&session, &op) {
            Ok(true) => self.repeated(&session).await,
            Ok(false) => Answer::NotStored,
            Err(error) => {
                tracing::error!(session, op, %error, "nobody knows whether a command is stored");
                Answer::Unknown
            }
        }
    }

    async fn repeated(&self, session: &str) -> Answer {
        self.show(session).await;
        Answer::Repeated { waiting: None }
    }
}

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> ActorCommands for Commands<B, E> {
    fn give(&self, command: ActorCommand) -> BoxFuture<'_, Answer> {
        Box::pin(self.ask(command))
    }
}
