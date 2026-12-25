//! Another session took over the work of this one. What its agent certainly never got
//! goes there, once, and under the same ID. Everything else settles here.
//!
//! The session gives a notice back only if it did not send it. Without that word the
//! notice stays, so two agents never get the same one. A session that had it before
//! never gets it again.
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    Because, Command, Entry, Kept, Moving, PREFIX, Reply, SESSION, State, Turn, Wake, after, new,
};
use crate::{
    actor_runtime::{ActorInput, Delivered},
    matrix_session_rules::work::{Command as ToSession, NoticeState},
};

/// As the main Store says it.
const REASON: &str = "handed_off";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    pub by: Option<String>,
    pub revision: u64,
}

/// The revisions that the session waits for an answer to.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owed {
    pub following: Option<u64>,
    pub drained: Option<u64>,
}

/// To `session:<id>`, which has asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "handoff", rename_all = "snake_case", deny_unknown_fields)]
pub enum Answer {
    /// Nothing that went to an earlier successor is still on its way.
    Following { revision: u64 },
    /// Nothing is on its way, and the session was asked for nothing.
    Drained { revision: u64 },
}

/// Between the notices of two sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "relay", rename_all = "snake_case", deny_unknown_fields)]
pub enum Say {
    /// The notice is yours.
    Pass {
        notice: String,
        subject: String,
        kept: Kept,
    },
    /// It has a row here.
    Taken { notice: String },
}

/// What another session's notices say, or what became of the own word to them.
pub(super) enum Relay {
    From(String, Say),
    /// There is no such session.
    Back(Say),
}

impl Relay {
    pub(super) fn is(payload: &Value) -> bool {
        payload.get("relay").is_some()
    }

    pub(super) fn of(input: &ActorInput<Command>) -> Result<Option<Self>> {
        Ok(match input {
            ActorInput::Delivered(Delivered::Message { from, payload }) if Self::is(payload) => {
                let from = from.strip_prefix(PREFIX);
                let from = from.context("only the notices of a session pass one on")?;
                Some(Self::From(from.to_owned(), Say::deserialize(payload)?))
            }
            ActorInput::Delivered(Delivered::Undelivered { payload, .. }) if Self::is(payload) => {
                Some(Self::Back(Say::deserialize(payload)?))
            }
            _ => None,
        })
    }

    pub(super) fn notice(&self) -> &str {
        match self {
            Self::From(_, Say::Pass { notice, .. } | Say::Taken { notice })
            | Self::Back(Say::Pass { notice, .. } | Say::Taken { notice }) => notice,
        }
    }
}

/// As the main Store's way tells it.
fn text(source: &str, text: &str) -> String {
    const START: &str = "[Matrix] For the session you took over";
    if text.starts_with(START) {
        return text.to_owned();
    }
    format!("{START} ({source}), which never saw this notice:\n\n{text}")
}

/// Where a notice of these rows stands.
trait Leaving {
    fn passed_to(&self) -> Option<&str>;
    /// The session has not said yet whether it gives the notice back.
    fn asked_for(&self) -> bool;
}

impl Leaving for Entry {
    fn passed_to(&self) -> Option<&str> {
        match &self.moving {
            Some(Moving::To(to)) if self.notice.state == State::Enqueued => Some(to),
            _ => None,
        }
    }

    fn asked_for(&self) -> bool {
        let asked = self.withdraw.is_some() || self.moving == Some(Moving::Asked);
        self.notice.state == State::Enqueued && !self.turn_over && self.left.is_none() && asked
    }
}

impl Turn<'_> {
    /// The successor, if it may have this notice.
    fn next(&self, kept: &Kept) -> Option<String> {
        let by = self.state.handoff.as_ref()?.by.as_ref()?;
        let had = by == self.session || kept.had.contains(by);
        (!had).then(|| by.clone())
    }

    /// Ask the session for a notice that another one should get. The caller stores the
    /// entry.
    pub(super) fn leave(&mut self, entry: &mut Entry) -> Result<()> {
        let replaced = (self.state.handoff.as_ref()).is_some_and(|handoff| handoff.by.is_some());
        let may_go = entry.notice.state == State::Enqueued
            && !entry.turn_over
            && entry.left.is_none()
            && entry.withdraw.is_none();
        if !replaced || !may_go {
            return Ok(());
        }
        let notice = entry.id.clone();
        match (&entry.moving, &entry.kept) {
            (Some(Moving::Held), Some(_)) => self.pass(entry),
            (Some(_), _) => Ok(()),
            // The watch of a reminder moves, and reminds again.
            (None, None) => {
                entry.withdraw = Some(serde_json::to_string(&Because::OutOfDate)?);
                self.say(ToSession::Untell { notice })
            }
            (None, Some(kept)) => {
                if self.next(kept).is_some() {
                    entry.moving = Some(Moving::Asked);
                    self.say(ToSession::Untell { notice })?;
                }
                Ok(())
            }
        }
    }

    /// The session certainly did not send it. It goes to the successor of now, if there
    /// is one that may have it, and is held otherwise.
    fn pass(&mut self, entry: &mut Entry) -> Result<()> {
        let kept = entry.kept.as_ref().context("nothing to pass on")?;
        let Some(to) = self.next(kept) else {
            entry.moving = Some(Moving::Held);
            return Ok(());
        };
        let mut had = kept.had.clone();
        had.push(self.session.to_owned());
        let pass = Say::Pass {
            notice: entry.id.clone(),
            subject: entry.subject.clone(),
            kept: Kept {
                text: text(self.session, &kept.text),
                source: kept.source.clone(),
                had,
            },
        };
        self.relay(&to, &pass)?;
        entry.moving = Some(Moving::To(to));
        Ok(())
    }

    fn relay(&mut self, to: &str, say: &Say) -> Result<()> {
        let to = format!("{PREFIX}{to}");
        self.out.messages.push((to, serde_json::to_value(say)?));
        Ok(())
    }

    /// Like [`after`] for a notice that the session was asked for.
    pub(super) fn given_back(&mut self, mut entry: Entry) -> Result<(Entry, Option<String>)> {
        if entry.kept.is_none() {
            return after(entry, NoticeState::Withdrawn);
        }
        self.pass(&mut entry)?;
        let tell = entry.tell.take();
        Ok((entry, tell))
    }

    pub(super) fn relayed(&mut self, relay: Relay, entry: Option<Entry>) -> Result<()> {
        match (relay, entry) {
            (
                Relay::From(
                    from,
                    Say::Pass {
                        notice,
                        subject,
                        kept,
                    },
                ),
                entry,
            ) => {
                if entry.is_none() {
                    ensure!(kept.had.last() == Some(&from), "it was never there");
                    // Neither the lease nor the generation of the other conversation
                    // means anything here.
                    self.first_told(new(notice.clone(), subject), kept, None, None)?;
                }
                self.relay(&from, &Say::Taken { notice })
            }
            (Relay::From(from, Say::Taken { .. }), Some(before)) => {
                if before.passed_to() != Some(&from) {
                    return Ok(());
                }
                let mut entry = before.clone();
                entry.notice.end(State::Unknown, REASON);
                self.update(&before, entry)
            }
            (Relay::Back(Say::Pass { .. }), Some(before)) if before.passed_to().is_some() => {
                // Nobody has it. A later successor may get it.
                let mut entry = before.clone();
                entry.moving = Some(Moving::Held);
                if let Some(because) = &entry.withdraw {
                    let (end, reason) = serde_json::from_str::<Because>(because)?.end();
                    entry.notice.end(end, reason);
                }
                self.update(&before, entry)
            }
            // The rows of a purged session are gone.
            _ => Ok(()),
        }
    }

    pub(super) fn replaced(
        &mut self,
        new: Handoff,
        entries: Vec<Entry>,
        by_session: bool,
    ) -> Result<()> {
        ensure!(
            new.by.as_deref() != Some(self.session),
            "it replaces itself"
        );
        let last = self.state.handoff.as_ref().map(|last| last.revision);
        let mut now = entries;
        if last.is_none_or(|last| last < new.revision) {
            self.state.handoff = Some(new.clone());
            for entry in &mut now {
                let before = entry.clone();
                self.leave(entry)?;
                self.update(&before, entry.clone())?;
            }
        }
        if by_session {
            self.state.owed.following = self.state.owed.following.max(Some(new.revision));
            self.pay(&now)
        } else {
            self.answer_host(!self.follows(&now));
            Ok(())
        }
    }

    pub(super) fn drain(&mut self, revision: u64, all: &[Entry], by_session: bool) -> Result<()> {
        if by_session {
            self.state.owed.drained = self.state.owed.drained.max(Some(revision));
            self.pay(all)
        } else {
            self.answer_host(!self.drained(all));
            Ok(())
        }
    }

    fn answer_host(&mut self, waits: bool) {
        self.out.reply = if waits { Reply::Waiting } else { Reply::Done };
    }

    /// Whether nothing is on its way to another one than the successor of now.
    fn follows(&self, all: &[Entry]) -> bool {
        let by = self.state.handoff.as_ref();
        let by = by.and_then(|handoff| handoff.by.as_deref());
        let watches = self.state.leaving.iter().map(|one| one.to.as_str());
        let notices = all.iter().filter_map(Leaving::passed_to);
        notices.chain(watches).all(|to| Some(to) == by)
    }

    /// Held and uncertain notices do not count: nothing more comes of them.
    fn drained(&self, all: &[Entry]) -> bool {
        let leaves = |entry: &Entry| entry.passed_to().is_some() || entry.asked_for();
        self.state.leaving.is_empty() && !all.iter().any(leaves)
    }

    /// Give the session the answers that are true now. `all`: every open notice.
    pub(super) fn pay(&mut self, all: &[Entry]) -> Result<()> {
        let mut answers = Vec::new();
        if self.follows(all) {
            let revision = self.state.owed.following.take();
            answers.extend(revision.map(|revision| Answer::Following { revision }));
        }
        if self.drained(all) {
            let revision = self.state.owed.drained.take();
            answers.extend(revision.map(|revision| Answer::Drained { revision }));
        }
        for answer in answers {
            let to = format!("{SESSION}{}", self.session);
            self.out.messages.push((to, serde_json::to_value(answer)?));
        }
        Ok(())
    }

    /// One notice less is on its way. Another turn looks at all of them.
    pub(super) fn may_owe(&mut self, before: &Entry, after: &Entry) -> Result<()> {
        let left = |entry: &Entry| entry.passed_to().is_some() || entry.asked_for();
        if self.state.owed != Owed::default() && left(before) && !left(after) {
            self.wake(self.call.now_ms, &Wake::Owed)?;
        }
        Ok(())
    }
}
