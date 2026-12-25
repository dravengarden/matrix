//! Drafts that move between an actor's session and another owner: the Trash of
//! the library, or the actor of another session. The ledger keeps the answers.
//!
//! Between two sessions, the one that has the draft hides it and asks the other.
//! That one stores its answer with the draft, which decides. Then the first gives
//! its draft away or shows it again, and the second lets its copy go. A step that
//! failed is repeated, and a start takes up what is left ([`Commands::settled`]).
use std::{sync::Arc, time::Duration};

use anyhow::{Context as _, Result, bail};
use matrix_codeact_runtime::bluegreen_pool::PoolBackend;

use super::{
    Command, Origin, PREFIX, Rule, State, Text,
    commands::{CONFLICT, Commands},
    load, rows,
};
use crate::{
    actor_ledger::{Connection, LocalCas},
    actor_runtime::ActorPackExecutor,
    core::ActorFacts,
    matrix_session_rules::{
        session::{Ask, CHANGE, HeldDraft, New, Text as Given},
        transfer::{Answer as Said, Reason, Record},
    },
    server::{
        actor_commands::{ActorCommand, Answer, Moved, Transfer},
        library::transfers::Unreadable,
    },
};

/// The IDs of moves between two sessions. The session that has the draft is the
/// next part.
const MOVE: &str = "move/";
/// How long a client waits for its move. It goes on after that.
const PATIENCE: Duration = Duration::from_secs(10);
const TRIES: u32 = 60;

/// What the rows say before the session answers.
#[derive(Default)]
pub struct Known {
    pub(super) record: Option<String>,
    same_text: bool,
}

impl Known {
    pub(super) fn read(
        db: &Connection,
        cas: &LocalCas,
        session: &str,
        (transfer, ask): (&str, &Ask),
        copied: &Option<Text>,
    ) -> Result<Self> {
        let same_text = if let Ask::Give { id, .. } = ask {
            let stored = rows::item(db, cas, session, id)?;
            let stored: Option<Text> = stored.map(|it| serde_json::from_str(&it)).transpose()?;
            stored.is_some() && stored == *copied
        } else {
            false
        };
        let record = rows::transfer(db, session, transfer)?;
        Ok(Self { record, same_text })
    }

    /// The rule decides with what the ledger knows, whatever the caller said.
    /// An answer that this version cannot read stays open.
    pub(super) fn tell(&self, rule: Rule) -> Result<Rule> {
        let Rule::Transfer {
            transfer, mut ask, ..
        } = rule
        else {
            return Ok(rule);
        };
        if let Ask::Give { same_text, .. } = &mut ask {
            *same_text = self.same_text;
        }
        let record = self.record.as_deref().map(serde_json::from_str);
        let known = record.transpose().context(Unreadable)?;
        Ok(Rule::Transfer {
            transfer,
            ask,
            known,
        })
    }
}

/// The message ID that comes with a draft.
pub(super) fn named(ask: &Ask) -> Option<&str> {
    match ask {
        Ask::Take { new, .. } => new.cmid.as_deref(),
        _ => None,
    }
}

const fn verb(ask: &Ask) -> &'static str {
    match ask {
        Ask::Take { .. } => "take",
        Ask::Give { .. } => "give",
        Ask::Answer => "ask",
        Ask::End => "end",
    }
}

fn offered<'a>(state: &'a State, transfer: &str) -> Option<&'a HeldDraft> {
    let is = |held: &&HeldDraft| held.transfer == transfer && held.to.is_some();
    state.held_drafts.iter().find(is)
}

/// A move between two sessions.
struct Way<'a> {
    transfer: &'a str,
    from: &'a str,
    to: &'a str,
    /// Who moves it. None: nobody any more, so what was not taken stays.
    by: Option<&'a Origin>,
}

impl<B: PoolBackend + 'static, E: ActorPackExecutor + 'static> Commands<B, E> {
    pub(super) fn decides(&self, session: &str, rule: Rule, text: Option<Text>) -> Command {
        let ActorFacts {
            open,
            unread,
            context,
        } = self.hub.actor_facts(session);
        Command::Decide {
            rule,
            open,
            unread,
            context,
            text,
            request: None,
            again: false,
        }
    }

    pub(super) fn state(&self, session: &str) -> Result<State> {
        let actor = format!("{PREFIX}{session}");
        load(self.host.actor_state(&actor, &self.scope)?)
    }

    pub(super) fn has(&self, session: &str) -> Result<bool> {
        let read = |db: &_| rows::generation(db, session);
        Ok(self.host.ledger().read(read)?.is_some())
    }

    pub(super) async fn transferred(&self, transfer: Transfer) -> Result<Option<Record>> {
        let Transfer {
            session,
            id,
            ask,
            text,
        } = transfer;
        let op = format!("transfer/{id}/{}", verb(&ask));
        let rule = Rule::Transfer {
            transfer: id.clone(),
            ask,
            known: None,
        };
        let text = text.map(|(text, content)| Text { text, content });
        let command = self.decides(&session, rule, text);
        match self.once(&session, &op, &command).await {
            Ok(_) => {}
            // It was asked with other words before. The first answer counts.
            Err(error) if error.to_string() == CONFLICT => {}
            Err(error) => return Err(error),
        }
        let read = |db: &_| rows::transfer(db, &session, &id);
        let record = self.host.ledger().read(read)?;
        let record = record.map(|record| serde_json::from_str(&record));
        record.transpose().context(Unreadable)
    }

    pub(super) async fn asks(
        &self,
        session: &str,
        transfer: &str,
        ask: Ask,
    ) -> Result<Option<Record>> {
        self.transferred(Transfer {
            session: session.to_owned(),
            id: transfer.to_owned(),
            ask,
            text: None,
        })
        .await
    }

    pub(super) async fn moved(self: Arc<Self>, draft: Moved) -> Result<Answer, Reason> {
        // To the end, also when the client has gone.
        let work = tokio::spawn(async move { self.moves(draft).await });
        match tokio::time::timeout(PATIENCE, work).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) | Err(_) => Ok(Answer::Unknown),
        }
    }

    async fn moves(&self, draft: Moved) -> Result<Answer, Reason> {
        let Moved {
            from,
            draft,
            to,
            by,
        } = draft;
        let transfer = format!("{MOVE}{from}/{}", uuid::Uuid::new_v4().simple());
        let offer = ActorCommand {
            session: from.clone(),
            op: format!("transfer/{transfer}/offer"),
            rule: Rule::OfferDraft {
                id: draft,
                transfer: transfer.clone(),
                to: to.clone(),
            },
            text: None,
            request: None,
            again: false,
        };
        match self.ask(offer).await {
            Answer::Done { .. } | Answer::Repeated { .. } | Answer::Unknown => {}
            answer @ (Answer::Refused(_) | Answer::NotStored) => return Ok(answer),
        }
        let way = Way {
            transfer: &transfer,
            from: &from,
            to: &to,
            by: Some(&by),
        };
        for tried in 0..TRIES {
            match self.carry(&way).await {
                Ok(Some(record)) => {
                    return match record.answer {
                        Said::Moved => Ok(Answer::Done {
                            events: Vec::new(),
                            sent: false,
                        }),
                        Said::Refused { reason } => Err(reason),
                    };
                }
                Ok(None) => return Ok(Answer::NotStored),
                Err(error) => {
                    tracing::warn!(from, to, transfer, %error, "a draft is on its way");
                }
            }
            tokio::time::sleep(Duration::from_millis(20 << tried.min(6))).await;
        }
        tracing::error!(from, to, transfer, "a draft waits for the next start");
        Ok(Answer::Unknown)
    }

    /// Take each step that is left. The answer of the session that was asked;
    /// none if the draft was never offered.
    async fn carry(&self, way: &Way<'_>) -> Result<Option<Record>> {
        let &Way {
            transfer,
            from,
            to,
            by,
        } = way;
        // One that is gone has no draft, and nobody asks it again.
        let there = self.has(to)?;
        let mut record = None;
        let state = self.state(from)?;
        if let Some(held) = offered(&state, transfer) {
            if there {
                if let Some(by) = by
                    && let Err(error) = self.hand_over(way, &state, &held.id, by).await
                {
                    tracing::warn!(to, transfer, %error, "a session takes no draft");
                }
                // This makes it certain, whatever became of the last command.
                record = self.asks(to, transfer, Ask::Answer).await?;
            }
            let moved = (record.as_ref()).is_some_and(|record| record.answer == Said::Moved);
            let rule = Rule::OfferEnded {
                transfer: transfer.to_owned(),
                moved,
            };
            let command = self.decides(from, rule, None);
            let op = format!("transfer/{transfer}/ended");
            self.once(from, &op, &command).await?;
            if !there {
                let reason = Reason::NeverTold;
                return Ok(Some(Record {
                    moves: None,
                    answer: Said::Refused { reason },
                    ended: true,
                }));
            }
        }
        if there {
            record = self.asks(to, transfer, Ask::End).await?;
        }
        Ok(record)
    }

    async fn hand_over(&self, way: &Way<'_>, state: &State, id: &str, by: &Origin) -> Result<()> {
        let item = state.drafts.iter().find(|item| item.id == id);
        let item = item.context("an offered draft is gone")?.clone();
        let text = (self.host.ledger()).read(|db| rows::item(db, self.host.cas(), way.from, id))?;
        let text: Text = serde_json::from_str(&text.context("a draft has no text")?)?;
        // Its new author gives it a message ID when they send it.
        let foreign = !by.is_owner() && item.origin.as_ref() != Some(by);
        let ask = Ask::Take {
            new: New {
                id: item.id,
                cmid: item.cmid.filter(|_| !foreign),
                kind: item.kind,
                text: Given::Given,
            },
            origin: if by.is_owner() {
                item.origin
            } else {
                Some(by.clone())
            },
            schedule: item.schedule,
        };
        let transfer = Transfer {
            session: way.to.to_owned(),
            id: way.transfer.to_owned(),
            ask,
            text: Some((text.text, text.content)),
        };
        self.transferred(transfer).await?;
        Ok(())
    }

    pub(super) fn open_in(&self, session: &str) -> Result<Vec<String>> {
        let read = |db: &_| rows::open_transfers(db, session);
        let open = self.host.ledger().read(read)?;
        Ok(open.into_iter().map(|(transfer, _)| transfer).collect())
    }

    /// The open transfers of the library, by session.
    pub(super) fn open(&self) -> Result<Vec<(String, String)>> {
        self.open_of(|transfer| !transfer.starts_with(MOVE) && !transfer.starts_with(CHANGE))
    }

    pub(super) fn open_of(&self, of: impl Fn(&str) -> bool) -> Result<Vec<(String, String)>> {
        let mut open = Vec::new();
        for (session, _) in self.host.ledger().read(rows::owned)? {
            let transfers = self.open_in(&session)?.into_iter().filter(|it| of(it));
            open.extend(transfers.map(|transfer| (session.clone(), transfer)));
        }
        Ok(open)
    }

    /// End the moves between sessions that an earlier process left open. Nobody
    /// waits for them, so a draft that was not taken stays where it was. What
    /// fails stays hidden and held, and this can be repeated.
    pub(super) async fn settled(&self) -> Result<()> {
        let owned = self.host.ledger().read(rows::owned)?;
        let mut left = 0;
        for (session, _) in &owned {
            if let Err(error) = self.settle_in(session).await {
                tracing::error!(session, %error, "a moved draft stays held");
                left += 1;
            }
        }
        if left > 0 {
            bail!("{left} sessions have moved drafts that could not be settled");
        }
        Ok(())
    }

    async fn settle_in(&self, session: &str) -> Result<()> {
        let state = self.state(session)?;
        for held in &state.held_drafts {
            let Some(to) = &held.to else { continue };
            let way = Way {
                transfer: &held.transfer,
                from: session,
                to,
                by: None,
            };
            self.carry(&way).await?;
        }
        for transfer in self.open_in(session)? {
            let from = transfer
                .strip_prefix(MOVE)
                .and_then(|it| it.split_once('/'));
            let Some((from, _)) = from else { continue };
            // The one that has the draft goes first, with its own offers.
            if self.has(from)? && offered(&self.state(from)?, &transfer).is_some() {
                continue;
            }
            self.asks(session, &transfer, Ask::End).await?;
        }
        Ok(())
    }
}
