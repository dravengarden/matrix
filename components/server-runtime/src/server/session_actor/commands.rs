//! Brings what clients ask of a session's queue to its actor.
use std::sync::Arc;

use anyhow::{Context as _, Result};
use futures::future::BoxFuture;
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;

use super::{Command, PREFIX, Refused, Reply, Text, asked, give, queue::now_ms};
use crate::{
    actor_ledger::{PromptPayer, prompt_holds},
    actor_runtime::{ActorPackExecutor, ActorRuntimeHost},
    core::{ActorFacts, Hub},
    matrix_session_rules::{
        transfer::{Reason, Record},
        work,
    },
    server::{
        actor_commands::{
            ActorCommand, ActorCommands, Answer, Changes, HeldPrompts, Moved, OpenLease, Transfer,
        },
        managed_calls::moved_session::Desk,
    },
};

/// What the ledger says when it knows the operation with another input.
pub(super) const CONFLICT: &str = "operation conflict";

pub struct Commands<B, E> {
    pub(super) host: Arc<ActorRuntimeHost<B, E>>,
    pub(super) scope: String,
    pub(super) hub: Hub,
    /// The next tries that fail, before or after the ledger has the command.
    #[cfg(test)]
    pub faults: parking_lot::Mutex<std::collections::VecDeque<Fault>>,
    #[cfg(test)]
    pub died: tokio::sync::Notify,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Before,
    After,
    /// And nobody can read the ledger then.
    Gone,
    /// This one works.
    Nothing,
    /// The process ends before or after the commit.
    DiesBefore,
    DiesAfter,
}

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> Commands<B, E> {
    fn payer(&self, session: &str) -> PromptPayer {
        PromptPayer::new(
            format!("{PREFIX}{session}"),
            self.hub.session_account(session),
        )
    }

    #[must_use]
    pub fn new(host: Arc<ActorRuntimeHost<B, E>>, scope: String, hub: Hub) -> Self {
        Self {
            host,
            scope,
            hub,
            #[cfg(test)]
            faults: parking_lot::Mutex::default(),
            #[cfg(test)]
            died: tokio::sync::Notify::new(),
        }
    }

    pub(super) async fn once(
        &self,
        session: &str,
        op: &str,
        command: &Command,
    ) -> Result<Option<Reply>> {
        #[cfg(test)]
        let fault = self.faults.lock().pop_front();
        #[cfg(test)]
        let fault = fault.filter(|fault| *fault != Fault::Nothing);
        #[cfg(test)]
        let step = op.rsplit('/').next().unwrap_or_default();
        #[cfg(test)]
        crate::store::preferences::faults::hit(&format!("before {step}"))?;
        #[cfg(test)]
        if fault == Some(Fault::DiesBefore) {
            self.died.notify_one();
            std::future::pending::<()>().await;
        }
        #[cfg(test)]
        anyhow::ensure!(
            matches!(fault, None | Some(Fault::After | Fault::DiesAfter)),
            "the ledger failed"
        );
        let reply = asked(&self.host, &self.scope, session, (op, now_ms()), command).await;
        #[cfg(test)]
        crate::store::preferences::faults::hit(&format!("after {step}"))?;
        #[cfg(test)]
        if fault == Some(Fault::DiesAfter) {
            self.died.notify_one();
            std::future::pending::<()>().await;
        }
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

    pub(super) async fn ask(&self, command: ActorCommand) -> Answer {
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
        self.answer(session, op, command).await
    }

    async fn answer(&self, session: String, op: String, command: Command) -> Answer {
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
                Ok(None | Some(Reply::Worked { .. })) => return self.repeated(&session).await,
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
    fn changes(self: Arc<Self>) -> Arc<dyn Changes> {
        self
    }

    fn give(&self, command: ActorCommand) -> BoxFuture<'_, Answer> {
        Box::pin(self.ask(command))
    }

    fn deliver_widget(
        &self,
        click: crate::server::actor_commands::RecoveredClick,
    ) -> BoxFuture<'_, Answer> {
        Box::pin(async move {
            use super::widgets::{Action, Write};
            let ActorFacts {
                open,
                unread,
                context,
            } = self.hub.actor_facts(&click.session);
            let op = format!("widget/{}/{}", click.movement, click.cmid);
            let write = Write {
                movement: click.movement,
                admitted: click.admitted,
                action: Action::Deliver {
                    cmid: click.cmid,
                    message: click.message,
                    item: click.item,
                    open,
                    unread,
                    context,
                },
            };
            self.answer(click.session, op, Command::Widget(Box::new(write)))
                .await
        })
    }

    fn transfer(&self, transfer: Transfer) -> BoxFuture<'_, Result<Option<Record>>> {
        Box::pin(self.transferred(transfer))
    }

    fn move_draft(self: Arc<Self>, draft: Moved) -> BoxFuture<'static, Result<Answer, Reason>> {
        Box::pin(self.moved(draft))
    }

    fn settle_moves(&self) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.settled())
    }

    fn work<'a>(
        &'a self,
        session: &'a str,
        command: work::Command,
    ) -> BoxFuture<'a, Result<Option<work::Answer>>> {
        Box::pin(Desk::give(self, session, command))
    }

    fn look<'a>(
        &'a self,
        session: &'a str,
        items: work::Look,
    ) -> BoxFuture<'a, Result<work::Seen>> {
        Box::pin(Desk::look(self, session, items))
    }

    fn open_leases(&self, kind: work::WorkKind) -> Result<Vec<OpenLease>> {
        let ledger = self.host.ledger();
        let open = ledger.read(|db| crate::session_rows::open_leases(db, kind.name()))?;
        let lease = |(session, work, state): (String, String, String)| {
            Ok(OpenLease {
                session,
                work,
                state: work::LeaseState::of_row(Some(&state)).context("an unknown lease")?,
            })
        };
        open.into_iter().map(lease).collect()
    }

    fn open_transfers(&self) -> Result<Vec<(String, String)>> {
        self.open()
    }

    fn held_prompts<'a>(&'a self, session: &'a str) -> BoxFuture<'a, Result<Vec<HeldPrompts>>> {
        let payer = self.payer(session);
        let host = Arc::clone(&self.host);
        let read = move || {
            let holds = host.ledger().read(|db| prompt_holds(db, &payer))?;
            let told = holds.into_iter().map(|hold| HeldPrompts {
                id: hold.id,
                since_ms: hold.held_at_ms,
                account: !hold.actor.starts_with(PREFIX),
            });
            Ok(told.collect())
        };
        Box::pin(async move { tokio::task::spawn_blocking(read).await? })
    }

    fn release_prompts<'a>(
        &'a self,
        session: &'a str,
        holds: Vec<i64>,
    ) -> BoxFuture<'a, Result<()>> {
        let payer = self.payer(session);
        let host = Arc::clone(&self.host);
        // An ID is never used again, so a second release ends no later hold.
        let release = move || host.release_prompts(payer, holds);
        Box::pin(async move { tokio::task::spawn_blocking(release).await? })
    }
}
