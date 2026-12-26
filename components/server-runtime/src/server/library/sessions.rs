//! The sessions with which the library moves drafts, whoever has their queue:
//! an actor, or still the Hub ([`transfers`]). Both follow the same rule.
use std::sync::Arc;

use anyhow::{Context as _, Result};

use super::{
    HomeAdmissionHttpService, commands,
    transfers::{self, Restored},
};
use crate::{
    core::Hub,
    matrix_session_rules::{
        session::{Ask, Delivery as RuleDelivery, Kind, New, Schedule, Text},
        transfer::{Answer, Record},
    },
    model::{Delivery, QueuedMessage},
    server::actor_commands::{self, ActorCommands, Source, Transfer},
    store::{
        Store,
        library::{documents, rows, side::HomeLibrary},
    },
};

pub struct Sessions<'a> {
    pub hub: &'a Hub,
    pub store: &'a Store,
    pub actors: &'a Source,
}

impl Sessions<'_> {
    /// The way to the actor of this session. None: the Hub has it.
    fn actor(&self, session: &str) -> Result<Option<&Arc<dyn ActorCommands>>> {
        if !self.hub.is_actor_session(session) {
            return Ok(None);
        }
        let actors = self.actors.actors();
        Ok(Some(actors.context(actor_commands::NOT_STORED)?))
    }

    /// See [`transfers::take`].
    ///
    /// # Errors
    /// When the session cannot be changed now. [`Self::ask`] makes it certain
    /// that nothing moves later.
    pub async fn take(&self, session: &str, transfer: &str, draft: Restored) -> Result<Record> {
        let Some(actor) = self.actor(session)? else {
            return transfers::take(self.hub, self.store, session, transfer, draft).await;
        };
        let ask = Ask::Take {
            new: New {
                id: taken_item(session, transfer),
                cmid: Some(draft.cmid),
                kind: if draft.is_recovery {
                    Kind::Recovery
                } else {
                    Kind::Prompt
                },
                text: Text::Given,
            },
            origin: draft.origin.map(actor_commands::origin),
            schedule: None,
        };
        let text = Some((draft.text, draft.content));
        answered(actor, session, transfer, ask, text).await
    }

    /// See [`transfers::give`]. `copied` is the draft as clients see it.
    ///
    /// # Errors
    /// As [`Self::take`].
    pub async fn give(
        &self,
        session: &str,
        transfer: &str,
        copied: QueuedMessage,
    ) -> Result<Record> {
        let Some(actor) = self.actor(session)? else {
            return transfers::give(self.hub, self.store, session, transfer, copied).await;
        };
        let id = self.hub.actor_item(session, &copied.id);
        let schedule = copied.schedule.map(|at| Schedule {
            at_ms: at.fire_at_ms,
            delivery: match at.delivery {
                Delivery::Back => RuleDelivery::Queue,
                Delivery::Front => RuleDelivery::Front,
            },
            by: at.scheduled_by.map(actor_commands::origin),
        });
        let ask = Ask::Give {
            draft: copied.cmid.unwrap_or_else(|| id.clone()),
            id,
            schedule,
            same_text: false,
        };
        let text = Some((copied.text, copied.content));
        answered(actor, session, transfer, ask, text).await
    }

    /// See [`transfers::ask`].
    ///
    /// # Errors
    /// When the Store or the ledger fails.
    pub async fn ask(&self, session: &str, transfer: &str) -> Result<Record> {
        match self.actor(session)? {
            None => transfers::ask(self.store, session, transfer).await,
            Some(actor) => answered(actor, session, transfer, Ask::Answer, None).await,
        }
    }

    /// See [`transfers::end`].
    ///
    /// # Errors
    /// When the Store or the ledger fails. The draft stays held then.
    pub async fn end(&self, session: &str, transfer: &str) -> Result<()> {
        match self.actor(session)? {
            None => transfers::end(self.hub, self.store, session, transfer).await,
            Some(actor) => {
                let ended = asked(session, transfer, Ask::End, None);
                actor.transfer(ended).await.map(drop)
            }
        }
    }

    /// End what an earlier process left open: the library follows the answer of
    /// the session, and only then the session lets the draft go. A session with
    /// an unreadable answer is left as it is.
    ///
    /// # Errors
    /// When the Store or the ledger fails. What is left stays hidden and held,
    /// and this can be repeated.
    pub async fn settle(&self, home: &Arc<HomeAdmissionHttpService>) -> Result<()> {
        let ledger = home.ledger().await.context("the Home has no ledger")?;
        let library = commands(home);
        let left = documents::pending_transfers(&ledger)?;
        self.follow(left, |end| library.command(end)).await?;
        let mut open = transfers::open_ids(self.store).await?;
        if let Some(actors) = self.actors.actors() {
            open.extend(actors.open_transfers()?);
        }
        self.let_go(open).await
    }

    /// The same for one session. The caller has its lock, so none of
    /// its moves runs.
    ///
    /// # Errors
    /// As [`Self::settle`].
    pub async fn settle_session(&self, session: &str, home: &Arc<HomeLibrary>) -> Result<()> {
        let mut left = home.read(documents::transfers).await?;
        left.retain(|transfer| transfer.session == session);
        self.follow(left, |end| home.command(end)).await?;
        let mut open = transfers::open_ids(self.store).await?;
        if let Some(actors) = self.actors.actors() {
            open.extend(actors.open_transfers()?);
        }
        open.retain(|(of, _)| of == session);
        self.let_go(open).await
    }

    /// The library does what the sessions answered.
    async fn follow<F: Future<Output = Result<rows::Reply>>>(
        &self,
        left: Vec<documents::Transfer>,
        library: impl Fn(rows::Command) -> F,
    ) -> Result<()> {
        for left in left {
            if self.hub.is_left_out(&left.session) {
                continue;
            }
            let answered = async {
                transfers::held(self.store, &left.session).await?;
                self.ask(&left.session, &left.id).await
            };
            let Some(record) = transfers::readable(&left.session, answered.await)? else {
                continue;
            };
            let end = rows::Command::EndTransfer {
                transfer: left.id,
                owner: left.owner,
                operation: left.operation,
                commit: record.answer == Answer::Moved,
            };
            library(end).await?;
            #[cfg(test)]
            crate::store::preferences::faults::hit("after the library ended")?;
        }
        Ok(())
    }

    /// Only now. An answer of just before is open too.
    async fn let_go(&self, open: Vec<(String, String)>) -> Result<()> {
        for (session, transfer) in open {
            if self.hub.is_left_out(&session) {
                continue;
            }
            transfers::readable(&session, self.end(&session, &transfer).await)?;
        }
        Ok(())
    }
}

/// The item that an actor makes of a draft: the same for a repeat, and never that
/// of another draft.
pub fn taken_item(session: &str, transfer: &str) -> String {
    let hash = crate::admin::hex_sha256(format!("{session}/{transfer}").as_bytes());
    format!("i{}", &hash[..24])
}

fn asked(
    session: &str,
    transfer: &str,
    ask: Ask,
    text: Option<(String, Vec<serde_json::Value>)>,
) -> Transfer {
    Transfer {
        session: session.to_owned(),
        id: transfer.to_owned(),
        ask,
        text,
    }
}

async fn answered(
    actor: &Arc<dyn ActorCommands>,
    session: &str,
    transfer: &str,
    ask: Ask,
    text: Option<(String, Vec<serde_json::Value>)>,
) -> Result<Record> {
    let record = (actor.transfer(asked(session, transfer, ask, text))).await?;
    record.context("a session answers every question")
}
