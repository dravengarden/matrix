//! What waits in a session goes to the actor of another one: when a new agent goes
//! on with the work, and when somebody takes that back.
//!
//! The source holds itself first (`HandOver`). Here the destination gets everything
//! in one commit, which decides, and then the source hears of it. A change that an
//! earlier process left open is ended by the start with what the ledger says; the
//! start gives nothing to anybody.
use std::{sync::Arc, time::Duration};

use anyhow::{Context as _, Result, bail, ensure};
use futures::future::BoxFuture;
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    Command, Known, Reply, Rule, SessionActor, Text, Turn,
    commands::{CONFLICT, Commands},
    load_known, rows, shown,
};
use crate::{
    actor_ledger::{Connection, PromptPayer, only_held_before},
    actor_runtime::{ActorPackExecutor, Decision},
    core::ActorFacts,
    matrix_session_rules::{
        session::{
            Ask, CHANGE, Consumed, Context, Event, Facts, Input, Kind, Load, Message, New,
            Text as Given,
        },
        transfer::{Answer as Said, Reason, Record},
    },
    server::{
        actor_commands::{Change, Changes, Moves, Way, Words},
        library::transfers::Unreadable,
    },
    session_rows::{ClientId, SessionTables, Use},
};

/// Until the answer of the other session is certain. That takes more than a minute
/// at most.
const TRIES: u32 = 60;

/// Everything that comes, with the text of each item.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brought {
    pub change: String,
    /// None from an earlier release.
    #[serde(default)]
    pub from: Option<String>,
    pub load: Load,
    pub texts: shown::Texts,
    pub open: bool,
    pub unread: bool,
    pub context: Context,
}

fn was_used(db: &Connection, session: &str, cmid: &str) -> Result<bool> {
    let taken = rows::command(db, session, ClientId::Message(cmid))?;
    Ok(taken.is_some() || rows::used(db, session, cmid, Use::Ever)?)
}

impl Brought {
    fn message(&self) -> Option<&String> {
        self.load.message.as_ref()?.new.cmid.as_ref()
    }

    /// `payer` says who pays for the prompts of a session.
    pub(super) fn look(
        &self,
        db: &Connection,
        session: &str,
        known: &mut Known,
        payer: impl Fn(&str) -> PromptPayer,
    ) -> Result<()> {
        known.transfer.record = rows::transfer(db, session, &self.change)?;
        // A new session has a balance of its own, and would send at once what the owner
        // has not released.
        if let Some(from) = self.from.as_deref()
            && known.transfer.record.is_none()
            && self.load.has_automatic()
        {
            known.brings_hold = only_held_before(db, &payer(from), &payer(session))?;
            known.prompts_held |= known.brings_hold;
        }
        if let Some(cmid) = self.message()
            && was_used(db, session, cmid)?
        {
            known.messages.push(cmid.clone());
        }
        Ok(())
    }
}

impl SessionActor {
    pub(super) fn takes_over(
        &self,
        id: &str,
        now_ms: i64,
        state: Option<Value>,
        brought: Brought,
        known: Known,
    ) -> Result<Decision<Value, Reply>> {
        // An answer that this version cannot read stays open.
        let record = known.transfer.record.as_deref();
        let record: Option<Record> = record
            .map(serde_json::from_str)
            .transpose()
            .context(Unreadable)?;
        let message = brought.message().cloned().filter(|_| record.is_none());
        let turn = Turn {
            actor: self,
            id,
            generation: known.generation.context("the Hub has this session")?,
            now_ms,
            before: load_known(self.hub.as_ref(), id, state)?,
            supervision: None,
            asked: None,
            by_message: false,
            unstarted: false,
        };
        let input = Input {
            facts: Facts {
                open: brought.open,
                unread: brought.unread,
                context: brought.context,
                known: known.messages,
                prompts_held: known.prompts_held,
            },
            command: Rule::TakeOver {
                change: brought.change,
                load: Box::new(brought.load),
                known: record,
            },
        };
        let mut texts = brought.texts;
        let mut decision = turn.decide_with(input, |item| texts.remove(item), message, None)?;
        let moved = |event: &Event| matches!(event, Event::TransferAnswered { record, .. } if record.answer == Said::Moved);
        let took =
            matches!(&decision.reply, Reply::Done { events, .. } if events.iter().any(moved));
        if known.brings_hold && took {
            let (payer, rows) = (self.payer(id), decision.rows.take());
            decision.rows = Some(Box::new(move |home, meta| {
                home.core::<SessionTables, _>(|tx| tx.keep_prompts_held(&payer))?;
                rows.map_or(Ok(()), |rows| rows(home, meta))
            }));
        }
        Ok(decision)
    }
}

/// The session that a change goes to.
fn destination(name: &str) -> Result<&str> {
    let to = name.strip_prefix(CHANGE).and_then(|it| it.rsplit_once('/'));
    to.map(|(_, to)| to).context("a change without a session")
}

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> Commands<B, E> {
    /// What goes over, without the message.
    fn load_of(&self, change: &Change) -> Result<(Load, shown::Texts)> {
        let state = self.state(&change.from)?;
        let held = state.change() == Some(&change.name);
        ensure!(held, "the session is not held for this change");
        let read = |db: &_| shown::texts(db, self.host.cas(), &change.from);
        let mut stored = self.host.ledger().read(read)?;
        let consumed = match &change.way {
            Way::There { made_of, .. } => made_of.as_ref().map(|(id, (text, content))| {
                let same = |now: &Text| (&now.text, &now.content) == (text, content);
                let same_text = stored.get(id).is_some_and(same);
                Consumed { id, same_text }
            }),
            Way::Back { cmid } => {
                let mut queue = state.queue.iter();
                let message = queue.find(|item| item.cmid.as_ref() == Some(cmid));
                let id = &message.context("the message does not wait")?.id;
                let same_text = true;
                Some(Consumed { id, same_text })
            }
        };
        let back = matches!(change.way, Way::Back { .. });
        let load = state.load(&change.name, &change.by, back, consumed);
        let mut texts = shown::Texts::new();
        for item in load.queue.iter().chain(&load.drafts) {
            let text = stored.remove(&item.id).context("an item has no text")?;
            texts.insert(item.id.clone(), text);
        }
        Ok((load, texts))
    }

    async fn give_over(&self, change: &Change) -> Result<()> {
        let (mut load, mut texts) = self.load_of(change)?;
        if let Way::There { cmid, message, .. } = &change.way {
            let id = format!("change-{cmid}");
            let (text, content) = message.clone();
            texts.insert(id.clone(), Text { text, content });
            load.message = Some(Message {
                new: New {
                    id,
                    cmid: Some(cmid.clone()),
                    kind: Kind::Prompt,
                    text: Given::Given,
                },
                origin: Some(change.by.clone()),
                by: change.by.clone(),
            });
        }
        let ActorFacts {
            open,
            unread,
            context,
        } = self.hub.actor_facts(&change.to);
        let command = Command::Change(Box::new(Brought {
            change: change.name.clone(),
            from: Some(change.from.clone()),
            load,
            texts,
            open,
            unread,
            context,
        }));
        let op = format!("transfer/{}/take", change.name);
        self.once(&change.to, &op, &command).await.map(drop)
    }

    async fn gives_over(&self, change: &Change) -> Moves {
        let (to, name) = (change.to.as_str(), change.name.as_str());
        if let Err(error) = self.give_over(change).await {
            let error = format!("{error:#}");
            tracing::warn!(to, name, error, "a session does not take over");
        }
        // This makes it certain, whatever became of the command.
        for tried in 0..TRIES {
            match self.asks(to, name, Ask::Answer).await {
                Ok(Some(record)) => {
                    return match record.answer {
                        Said::Moved => Moves::Moved,
                        Said::Refused { reason } => Moves::Refused(reason),
                    };
                }
                Ok(None) => return Moves::Refused(Reason::NeverTold),
                Err(error) => {
                    tracing::warn!(to, name, %error, "nobody knows whether a session took over");
                }
            }
            tokio::time::sleep(Duration::from_millis(20 << tried.min(6))).await;
        }
        tracing::error!(to, name, "a change of the agent waits for the next start");
        Moves::Unknown
    }

    async fn ends(&self, name: &str, from: &str, moved: bool) -> Result<()> {
        if self.has(from)? && self.state(from)?.change() == Some(name) {
            let change = name.to_owned();
            let command = self.decides(from, Rule::HandedOver { change, moved }, None);
            let op = format!("transfer/{name}/ended");
            match self.once(from, &op, &command).await {
                // It ended with other facts, in a command whose answer was lost.
                Err(error) if error.to_string() != CONFLICT => return Err(error),
                _ => {}
            }
            let still = self.state(from)?.change() == Some(name);
            ensure!(!still, "the session is still held");
        }
        let to = destination(name)?;
        if self.has(to)? {
            // Also one that was only asked is open until then.
            self.asks(to, name, Ask::End).await?;
        }
        Ok(())
    }
}

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> Changes for Commands<B, E> {
    fn carried(&self, change: &Change) -> Result<Vec<String>> {
        let (load, _) = self.load_of(change)?;
        Ok(load.queue.into_iter().map(|item| item.id).collect())
    }

    fn take(self: Arc<Self>, change: Change) -> BoxFuture<'static, Moves> {
        Box::pin(async move { self.gives_over(&change).await })
    }

    fn end<'a>(&'a self, name: &'a str, from: &'a str, moved: bool) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.ends(name, from, moved))
    }

    fn taken(&self, name: &str, cmid: Option<&str>) -> Result<bool> {
        let to = destination(name)?;
        let read = |db: &_| {
            let used = cmid.map(|cmid| was_used(db, to, cmid)).transpose()?;
            Ok((rows::transfer(db, to, name)?, used.unwrap_or_default()))
        };
        let (record, used) = self.host.ledger().read(read)?;
        let Some(record) = record else {
            if used {
                bail!("the session has the message, but not from this change");
            }
            return Ok(false);
        };
        let record: Record = serde_json::from_str(&record).context(Unreadable)?;
        Ok(record.answer == Said::Moved)
    }

    fn decided<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move {
            let to = destination(name)?;
            if !self.has(to)? {
                return Ok(false);
            }
            let record = self.asks(to, name, Ask::Answer).await?;
            Ok(record.is_some_and(|record| record.answer == Said::Moved))
        })
    }

    fn change_of(&self, session: &str) -> Result<Option<String>> {
        Ok(self.state(session)?.change().map(str::to_owned))
    }

    fn open(&self) -> Result<Vec<(String, String)>> {
        self.open_of(|transfer| transfer.starts_with(CHANGE))
    }

    fn open_in(&self, session: &str) -> Result<Vec<String>> {
        let mut open = Self::open_in(self, session)?;
        open.retain(|transfer| transfer.starts_with(CHANGE));
        Ok(open)
    }

    fn held(&self) -> Result<Vec<(String, String)>> {
        let mut held = Vec::new();
        for (session, _) in self.host.ledger().read(rows::owned)? {
            match self.state(&session) {
                Ok(state) => {
                    held.extend(state.change().map(|name| (session, name.to_owned())));
                }
                Err(error) => {
                    let error = format!("{error:#}");
                    tracing::error!(session, error, "nobody knows whether a session is held");
                }
            }
        }
        Ok(held)
    }

    fn words(&self, session: &str, cmid: &str) -> Result<Option<Words>> {
        let state = self.state(session)?;
        let mut queue = state.queue.iter();
        let Some(item) = queue.find(|item| item.cmid.as_deref() == Some(cmid)) else {
            return Ok(None);
        };
        let read = |db: &_| rows::item(db, self.host.cas(), session, &item.id);
        let text = self.host.ledger().read(read)?;
        let text: Text = serde_json::from_str(&text.context("an item has no text")?)?;
        Ok(Some((text.text, text.content)))
    }
}
