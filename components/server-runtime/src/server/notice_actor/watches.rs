//! The watches of a session. Whoever looks at the target (today
//! `peer_notices.rs::watch_prompt`) says what it saw, and with which text the
//! turn ended. The actor keeps what must not get lost: which watches there are,
//! results that wait for others, and which reminder was given.
use std::collections::HashMap;

use crate::matrix_session_rules::work::{Command as ToSession, NoticeSource, Role, Work, WorkKind};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use super::{Because, Change, Entry, PREFIX, Reply, Turn, Wake, wave};
use crate::actor_ledger::Connection;
use crate::actor_runtime::{ActorInput, Delivered};
use crate::store::notices::{
    ledger as notice_rows,
    watches::{self as rows, MOST, Reminders, Watch},
};

const LONGEST_MS: i64 = 24 * 60 * 60 * 1_000;
const MOST_REMINDERS: usize = 3;
/// For a lease that is kept in the same turn.
const LEASE_MS: i64 = 60_000;

/// `target` and `prompt` name one watch of the session.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "watch", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Both sessions hold a lease for [`work`], and keep it after this.
    Begin {
        target: String,
        prompt: String,
        owner: Option<String>,
        kind: String,
        sender_born_ms: Option<i64>,
        target_born_ms: Option<i64>,
        /// Of the conversation of this session.
        clear_generation: u64,
    },
    /// The call that is still waiting gets the result.
    Offer { target: String, prompt: String },
    /// The turn has ended, and this is what to say.
    Settle {
        target: String,
        prompt: String,
        text: String,
        may_wait: bool,
    },
    /// There is nothing to say.
    Drop { target: String, prompt: String },
    /// The target shows no activity. Without a text, somebody else was told.
    Remind {
        target: String,
        prompt: String,
        text: Option<String>,
    },
    /// It shows activity again.
    Active { target: String, prompt: String },
    /// The user wrote to this session, or another target needs the user: no
    /// result waits any longer.
    Flush,
    /// Matrix has restarted. Nobody waits for the others any more, and each watch
    /// ends a day after it began, wherever its row comes from.
    Resume,
    /// Another session took over the work of this one.
    Move {
        target: String,
        prompt: String,
        to: String,
    },
}

/// From `notices:<sender>` to the notices of the session that took over.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Moved {
    moved: Watch,
}

/// What the watches of a session have to decide about.
#[derive(Debug, Clone)]
pub(super) enum Event {
    Command(Command),
    Moved(Watch),
    /// The session that was to take it over is gone.
    Back(Watch),
    Wave,
    Expire {
        target: String,
        prompt: String,
    },
}

impl Event {
    pub(super) fn of(input: &ActorInput<super::Command>) -> Result<Option<Self>> {
        Ok(match input {
            ActorInput::Command(super::Command::Watch(command)) => {
                Some(Self::Command(command.clone()))
            }
            ActorInput::Delivered(Delivered::Message { from, payload })
                if from.starts_with(PREFIX) =>
            {
                Some(Self::Moved(Moved::deserialize(payload)?.moved))
            }
            ActorInput::Delivered(Delivered::Undelivered {
                recipient, payload, ..
            }) if recipient.starts_with(PREFIX) => {
                Some(Self::Back(Moved::deserialize(payload)?.moved))
            }
            ActorInput::Delivered(Delivered::Wake { payload, .. }) => {
                match Wake::deserialize(payload)? {
                    Wake::Again { .. } => None,
                    Wake::Wave => Some(Self::Wave),
                    Wake::Expire { target, prompt } => Some(Self::Expire { target, prompt }),
                }
            }
            _ => None,
        })
    }

    fn key(&self) -> Option<(&str, &str)> {
        match self {
            Self::Command(
                Command::Begin { target, prompt, .. }
                | Command::Offer { target, prompt }
                | Command::Settle { target, prompt, .. }
                | Command::Drop { target, prompt }
                | Command::Remind { target, prompt, .. }
                | Command::Active { target, prompt }
                | Command::Move { target, prompt, .. },
            )
            | Self::Expire { target, prompt } => Some((target, prompt)),
            Self::Moved(watch) | Self::Back(watch) => Some((&watch.target, &watch.prompt)),
            Self::Command(Command::Flush | Command::Resume) | Self::Wave => None,
        }
    }
}

pub struct Facts {
    /// Of this session, by target and prompt.
    all: Vec<Watch>,
    everywhere: usize,
    /// Those that this turn may tell or take back, as far as they exist.
    notices: HashMap<String, Entry>,
}

fn is(watch: &Watch, key: (&str, &str)) -> bool {
    (watch.target.as_str(), watch.prompt.as_str()) == key
}

/// The lease that both sessions of a watch hold.
#[must_use]
pub fn work(sender: &str, target: &str, prompt: &str) -> Work {
    Work {
        kind: WorkKind::Watch,
        id: rows::work_id(sender, target, prompt),
    }
}

fn lease(watch: &Watch) -> Work {
    Work {
        kind: WorkKind::Watch,
        id: watch.work.clone(),
    }
}

fn reminder(watch: &Watch, number: usize) -> String {
    let prefix = crate::agent_model::PEER_NOTICE_PREFIX;
    format!("{prefix}{}:{}:r{number}", watch.target, watch.prompt)
}

pub(super) fn all(db: &Connection, session: &str) -> Result<Facts> {
    Ok(Facts {
        all: rows::of(db, session)?,
        everywhere: rows::count(db)?,
        notices: HashMap::new(),
    })
}

pub(super) fn facts(db: &Connection, session: &str, event: &Event) -> Result<Facts> {
    let mut facts = all(db, session)?;
    let key = event.key();
    let of_key = |watch: &&Watch| key.is_some_and(|key| is(watch, key));
    let mut ids = Vec::new();
    // Results leave together, so there is only one such notice.
    let settles = matches!(event, Event::Command(Command::Settle { .. }));
    let leaving: Vec<_> = facts
        .all
        .iter()
        .filter(|watch| watch.result.is_some() || (settles && of_key(watch)))
        .map(|watch| (session, watch.target.as_str(), watch.prompt.as_str()))
        .collect();
    if !leaving.is_empty() {
        ids.push(wave::notice_id(&leaving));
    }
    if let Some(watch) = facts.all.iter().find(of_key) {
        ids.push(reminder(watch, watch.reminders.sent + 1));
        ids.extend(watch.reminders.standing.iter().cloned());
    }
    for id in ids {
        if let Some(entry) = notice_rows::one(db, session, &id)? {
            facts.notices.insert(id, entry);
        }
    }
    Ok(facts)
}

impl Turn<'_> {
    pub(super) fn watch(&mut self, event: Event, mut facts: Facts) -> Result<()> {
        let at = event
            .key()
            .and_then(|key| facts.all.iter().position(|watch| is(watch, key)));
        match event {
            Event::Command(begin @ Command::Begin { .. }) => return self.begin(begin, at, &facts),
            Event::Moved(watch) => {
                let work = lease(&watch);
                if at.is_some() {
                    // This session asks for the same turn already.
                    return self.say_to(&watch.target, ToSession::End { work });
                }
                self.hold(work)?;
                self.expire(&watch)?;
                // It began long ago: a full Home takes it too.
                self.changes.push(Change::PutWatch(watch));
                return Ok(());
            }
            Event::Back(watch) => {
                if at.is_some() {
                    return Ok(());
                }
                self.hold(lease(&watch))?;
                self.expire(&watch)?;
                self.changes.push(Change::PutWatch(watch));
                return Ok(());
            }
            Event::Command(Command::Flush) => return self.release(&mut facts),
            Event::Command(Command::Resume) => {
                for watch in facts.all.iter().filter(|watch| watch.result.is_none()) {
                    self.expire(watch)?;
                }
                return self.release(&mut facts);
            }
            Event::Wave => {
                let first = facts
                    .all
                    .iter()
                    .filter_map(|watch| Some(watch.result.as_ref()?.1));
                let due = first
                    .min()
                    .is_some_and(|since| hold_until(since) <= self.call.now_ms);
                return if due {
                    self.release(&mut facts)
                } else {
                    Ok(())
                };
            }
            Event::Command(_) | Event::Expire { .. } => {}
        }
        let Some(at) = at else {
            // It has ended. A repeat changes nothing.
            return Ok(());
        };
        if facts.all[at].result.is_some() {
            return Ok(());
        }
        if matches!(event, Event::Expire { .. })
            && self.call.now_ms < facts.all[at].started_at_ms.saturating_add(LONGEST_MS)
        {
            // The wake of an earlier watch of the same prompt.
            return Ok(());
        }
        match event {
            Event::Command(Command::Offer { .. }) => {
                if !facts.all[at].offered {
                    facts.all[at].offered = true;
                    self.changes.push(Change::PutWatch(facts.all[at].clone()));
                }
                self.release_if_last(&mut facts)
            }
            Event::Command(Command::Settle { text, may_wait, .. }) => {
                self.settle(at, text, may_wait, &mut facts)
            }
            Event::Command(Command::Drop { .. }) | Event::Expire { .. } => {
                self.take_reminders_back(at, &mut facts)?;
                let watch = facts.all.remove(at);
                self.remove(&watch)?;
                self.say(ToSession::End {
                    work: lease(&watch),
                })?;
                self.release_if_last(&mut facts)
            }
            Event::Command(Command::Remind { text, .. }) => self.remind(at, text, &mut facts),
            Event::Command(Command::Active { .. }) => {
                if !facts.all[at].reminders.standing.is_empty() {
                    self.take_reminders_back(at, &mut facts)?;
                    self.changes.push(Change::PutWatch(facts.all[at].clone()));
                }
                Ok(())
            }
            Event::Command(Command::Move { to, .. }) => self.move_to(at, &to, &mut facts),
            other => bail!("not about one watch: {other:?}"),
        }
    }

    pub(super) fn forget(&mut self, facts: Facts) -> Result<()> {
        self.changes.push(Change::Forget);
        for watch in &facts.all {
            self.remove(watch)?;
        }
        Ok(())
    }

    fn begin(&mut self, begin: Command, at: Option<usize>, facts: &Facts) -> Result<()> {
        let Command::Begin {
            target,
            prompt,
            owner,
            kind,
            sender_born_ms,
            target_born_ms,
            clear_generation,
        } = begin
        else {
            bail!("not a new watch")
        };
        if at.is_some() {
            return Ok(());
        }
        if facts.everywhere >= MOST {
            self.out.reply = Reply::Full;
            return Ok(());
        }
        self.state.clear_generation = self.state.clear_generation.max(clear_generation);
        let watch = Watch {
            work: work(self.session, &target, &prompt).id,
            target,
            prompt,
            owner,
            kind,
            started_at_ms: self.call.now_ms,
            sender_born_ms,
            target_born_ms,
            offered: false,
            result: None,
            reminders: Reminders::default(),
        };
        self.expire(&watch)?;
        self.changes.push(Change::BeginWatch(watch));
        Ok(())
    }

    fn expire(&mut self, watch: &Watch) -> Result<()> {
        let expire = Wake::Expire {
            target: watch.target.clone(),
            prompt: watch.prompt.clone(),
        };
        self.wake(watch.started_at_ms.saturating_add(LONGEST_MS), &expire)
    }

    /// The watch came from another session, which had the lease until now.
    fn hold(&mut self, work: Work) -> Result<()> {
        self.say(ToSession::Lease {
            work: work.clone(),
            role: Role::Owner,
            deadline_ms: self.call.now_ms.saturating_add(LEASE_MS),
        })?;
        self.say(ToSession::Keep { work })
    }

    /// The row goes, and the target is free. The own lease ends elsewhere.
    fn remove(&mut self, watch: &Watch) -> Result<()> {
        self.changes.push(Change::RemoveWatch {
            target: watch.target.clone(),
            prompt: watch.prompt.clone(),
        });
        let work = lease(watch);
        self.say_to(&watch.target, ToSession::End { work })
    }

    fn settle(&mut self, at: usize, text: String, may_wait: bool, facts: &mut Facts) -> Result<()> {
        self.take_reminders_back(at, facts)?;
        let first = !facts.all.iter().any(|watch| watch.result.is_some());
        facts.all[at].result = Some((text, self.call.now_ms));
        let open = facts.all.iter().filter(|watch| watch.is_open()).count();
        if wave::leaves_now(may_wait, open) {
            return self.release(facts);
        }
        let watch = facts.all[at].clone();
        // The target may go to the Trash, but not away.
        let work = lease(&watch);
        self.say_to(&watch.target, ToSession::Cleanup { work })?;
        self.changes.push(Change::PutWatch(watch));
        if first {
            self.wake(hold_until(self.call.now_ms), &Wake::Wave)?;
        }
        Ok(())
    }

    fn release_if_last(&mut self, facts: &mut Facts) -> Result<()> {
        if facts.all.iter().any(Watch::is_open) {
            return Ok(());
        }
        self.release(facts)
    }

    /// Tell the session all results in one notice.
    fn release(&mut self, facts: &mut Facts) -> Result<()> {
        let leaving: Vec<Watch> = facts
            .all
            .extract_if(.., |watch| watch.result.is_some())
            .collect();
        let Some(first) = leaving.first() else {
            return Ok(());
        };
        let members: Vec<_> = leaving
            .iter()
            .map(|watch| (self.session, watch.target.as_str(), watch.prompt.as_str()))
            .collect();
        let notice = wave::notice_id(&members);
        let texts: Vec<_> = leaving
            .iter()
            .filter_map(|watch| Some(watch.result.as_ref()?.0.as_str()))
            .collect();
        let text = match texts[..] {
            [one] => one.to_owned(),
            ref all => wave::combined(all),
        };
        // The lease of the first one ends with the notice, so that the session
        // is held until it has it.
        self.tell_about(notice, text, Some(lease(first)), facts)?;
        for (n, watch) in leaving.iter().enumerate() {
            self.remove(watch)?;
            if n > 0 {
                self.say(ToSession::End { work: lease(watch) })?;
            }
        }
        Ok(())
    }

    fn tell_about(
        &mut self,
        notice: String,
        text: String,
        ends: Option<Work>,
        facts: &mut Facts,
    ) -> Result<()> {
        let entry = facts.notices.remove(&notice);
        self.tell(
            super::Command::Tell {
                subject: notice.clone(),
                notice,
                text,
                source: NoticeSource::SessionNotice,
                clear_generation: self.state.clear_generation,
                ends,
            },
            entry,
        )
    }

    fn remind(&mut self, at: usize, text: Option<String>, facts: &mut Facts) -> Result<()> {
        let watch = &mut facts.all[at];
        if watch.reminders.idle || watch.reminders.sent >= MOST_REMINDERS {
            return Ok(());
        }
        watch.reminders.sent += 1;
        watch.reminders.idle = true;
        let notice = reminder(watch, watch.reminders.sent);
        if text.is_some() {
            watch.reminders.standing.push(notice.clone());
        }
        self.changes.push(Change::PutWatch(watch.clone()));
        match text {
            Some(text) => self.tell_about(notice, text, None, facts),
            None => Ok(()),
        }
    }

    /// Reminders that were not sent yet are wrong now. The caller stores the
    /// watch.
    fn take_reminders_back(&mut self, at: usize, facts: &mut Facts) -> Result<()> {
        for notice in std::mem::take(&mut facts.all[at].reminders.standing) {
            let entry = facts.notices.remove(&notice);
            self.untell(notice.clone(), notice, Because::OutOfDate, entry)?;
        }
        Ok(())
    }

    fn move_to(&mut self, at: usize, to: &str, facts: &mut Facts) -> Result<()> {
        // A target that stays idle is reported to the new session.
        if !facts.all[at].reminders.standing.is_empty() {
            self.take_reminders_back(at, facts)?;
            facts.all[at].reminders.idle = false;
        }
        let watch = facts.all.remove(at);
        self.changes.push(Change::RemoveWatch {
            target: watch.target.clone(),
            prompt: watch.prompt.clone(),
        });
        self.say(ToSession::End {
            work: lease(&watch),
        })?;
        let moved = serde_json::to_value(Moved { moved: watch })?;
        self.out.messages.push((format!("{PREFIX}{to}"), moved));
        self.release_if_last(facts)
    }
}

fn hold_until(since_ms: i64) -> i64 {
    let hold = i64::try_from(wave::HOLD.as_millis()).unwrap_or(i64::MAX);
    since_ms.saturating_add(hold)
}
