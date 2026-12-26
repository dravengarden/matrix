//! Notices that an actor has this session tell its agent, and the one prompt of
//! each call to it.
//!
//! Every change of the queue, or of the prompt on its way, can be a change of a
//! notice. So no command says what it does to one: at the end of each command
//! [`Turn::settle_notices`] looks where the notice is now.

use serde::{Deserialize, Serialize};

use super::super::work::{self, Answer, NoticeSource, NoticeState, RoundState, Work, WorkKind};
use super::items::{has_cmid, position};
use super::{
    Command, Context, Effect, Event, Item, Kind, LeaseAsk, Origin, Refusal, Stage, State, Turn,
};

/// What the session knows of a notice until it is purged itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_field_names)]
pub struct Row {
    pub state: NoticeState,
    /// Rises with each change of the state.
    pub revision: u64,
    /// Somebody took it back. It is not sent if it did not leave yet.
    pub untold: bool,
    /// Whoever told it by a message hears by message what becomes of it.
    pub reports: bool,
    /// Of the conversation that it belongs to.
    pub clear_generation: u64,
    /// For the prompt of a call: the first row of the transcript that can belong
    /// to its turn, if the session heard it.
    #[serde(default)]
    pub from_seq: Option<u64>,
}

impl Row {
    const fn new(state: NoticeState, reports: bool, clear_generation: u64) -> Self {
        Self {
            state,
            revision: 1,
            untold: false,
            reports,
            clear_generation,
            from_seq: None,
        }
    }

    /// What the row of a call's prompt says.
    #[must_use]
    pub const fn round(self) -> RoundState {
        match (self.state, self.from_seq) {
            (NoticeState::Waiting, _) => RoundState::Waiting,
            (NoticeState::Sending, _) => RoundState::Sending,
            (NoticeState::Sent { .. }, Some(from_seq)) => RoundState::Started { from_seq },
            // It arrived, but nobody knows where its turn begins. An earlier
            // answer must not be taken for this one.
            (NoticeState::Sent { .. } | NoticeState::Unconfirmed, from_seq) => {
                RoundState::Unconfirmed { from_seq }
            }
            (NoticeState::Withdrawn | NoticeState::Dropped, _) => RoundState::NeverStarted,
            (NoticeState::Unknown, _) => RoundState::Unknown,
        }
    }
}

/// A notice that may still change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    pub notice: String,
    pub row: Row,
    /// It joined a turn that ran, or the agent showed it. Its turn is the one that
    /// runs.
    #[serde(default)]
    pub joined: bool,
}

/// What became, in this command, of notices that are in no list any more.
#[derive(Default)]
pub(super) struct Left {
    /// Their own turn is over.
    pub over: Vec<String>,
    pub joined: Vec<String>,
    dropped: Vec<String>,
    /// Of the prompt that this command says has arrived.
    pub from_seq: Option<u64>,
    /// The notice that this command takes back.
    untell: Option<String>,
}

impl State {
    /// What this item says must not be told any more.
    fn unwanted(&self, item: &Item) -> bool {
        let is = |told: &&Told| item.cmid.as_ref() == Some(&told.notice);
        let told = self.notices.iter().find(is);
        told.is_some_and(|told| {
            let old = told.row.clear_generation < self.clear_generation;
            told.row.untold || (old && item.kind == Kind::Notice)
        })
    }

    /// Whether the head may not leave, although the command that took it back or
    /// cleared it has not come to its end.
    pub(super) fn head_is_unwanted(&self) -> bool {
        self.queue.first().is_some_and(|head| self.unwanted(head))
    }

    fn told(&mut self, notice: &str) -> Option<&mut Told> {
        self.notices.iter_mut().find(|told| told.notice == notice)
    }
}

impl Turn<'_> {
    pub(super) fn notices(&mut self, command: Command) -> Result<(), Refusal> {
        match command {
            Command::Tell {
                notice,
                source,
                clear_generation,
                ends,
                reports,
                stored,
            } => {
                if !self.repeated(&notice, reports, stored) {
                    self.tell(notice, source, clear_generation, reports)?;
                }
                // Also if the notice was taken back or cleared.
                if let Some((work, stored)) = ends {
                    self.lease(work, LeaseAsk::End, stored)?;
                }
            }
            Command::Untell {
                notice,
                reports,
                stored,
            } => self.untell(notice, reports, stored),
            Command::Round { call, cmid, stored } => self.round(call, cmid, stored)?,
            Command::Drop { cmid, stored } => self.untell(cmid, false, stored),
            Command::Cleared { generation } => {
                self.s.clear_generation = self.s.clear_generation.max(generation);
            }
            _ => {}
        }
        Ok(())
    }

    fn answer(&mut self, notice: String, answer: Answer, revision: u64) {
        self.events.push(Event::NoticeAnswered {
            notice,
            answer,
            revision,
        });
    }

    /// Whether the session knows this notice already. It queues nothing then,
    /// and only one that was taken back first gets an answer.
    fn repeated(&mut self, notice: &str, reports: bool, stored: Option<Row>) -> bool {
        let open = self.s.told(notice).map(|told| told.row);
        let Some(mut row) = open.or(stored) else {
            return false;
        };
        if row.state == NoticeState::Withdrawn {
            self.answer(notice.to_owned(), Answer::Withdrawn, row.revision);
        }
        // It was told without a message before, so nobody has reported on it.
        if reports && !row.reports {
            row.reports = true;
            row.revision += 1;
            if let Some(told) = self.s.told(notice) {
                told.row = row;
            } else {
                self.store(notice.to_owned(), row);
            }
            self.changed(notice.to_owned(), row);
        }
        true
    }

    fn tell(
        &mut self,
        notice: String,
        source: NoticeSource,
        clear_generation: Option<u64>,
        reports: bool,
    ) -> Result<(), Refusal> {
        // A session in the Trash takes it, and sends it after the restore.
        if self.s.trash.closing {
            return Err(Refusal::Work(work::Refusal::Closing));
        }
        if self.s.trash.moving || self.s.reserved_by.is_some() {
            return Err(Refusal::Work(work::Refusal::Reserved));
        }
        let current = self.s.clear_generation;
        let mut row = Row::new(
            NoticeState::Waiting,
            reports,
            clear_generation.unwrap_or(current),
        );
        if row.clear_generation < current {
            row.state = NoticeState::Dropped;
            self.store(notice.clone(), row);
            self.answer(notice, Answer::Cleared, row.revision);
            return Ok(());
        }
        self.queue(notice, Kind::Notice, source, reports);
        Ok(())
    }

    fn queue(&mut self, notice: String, kind: Kind, source: NoticeSource, reports: bool) {
        // The caller may have heard of a Clear before the session did.
        let mut row = Row::new(NoticeState::Waiting, reports, self.s.clear_generation);
        // It left before the session kept account of it. It may have arrived, so
        // nobody sends it.
        if self.accepted(&notice) || position(&self.s.queue, &notice).is_some() {
            row.state = NoticeState::Unconfirmed;
            self.store(notice.clone(), row);
            self.changed(notice, row);
            return;
        }
        self.answer(notice.clone(), Answer::Queued, row.revision);
        self.s.notices.push(Told {
            notice: notice.clone(),
            row,
            joined: false,
        });
        self.put(&notice);
        let by = Origin::controller(source.name());
        let item = Item {
            id: notice.clone(),
            cmid: Some(notice),
            kind,
            origin: Some(by.clone()),
            by: Some(by.clone()),
            schedule: None,
            request: None,
        };
        // Nobody has a turn started for a notice in a session that another one
        // took over.
        if kind == Kind::Notice && self.facts.context == Context::TakenOver {
            self.s.queue.push(item);
        } else {
            self.place(item, by, false, false, false);
        }
    }

    fn round(&mut self, call: String, cmid: String, stored: Option<Row>) -> Result<(), Refusal> {
        if self.repeated(&cmid, false, stored) {
            return Ok(());
        }
        self.takes_work()?;
        let work = Work {
            kind: WorkKind::Call,
            id: call,
        };
        if !self.s.leases.iter().any(|lease| lease.work == work) {
            return Err(Refusal::Work(work::Refusal::NoLease));
        }
        self.queue(cmid, Kind::Prompt, NoticeSource::ManagedCall, false);
        Ok(())
    }

    fn untell(&mut self, notice: String, reports: bool, stored: Option<Row>) {
        if let Some(told) = self.s.told(&notice) {
            told.row.untold = true;
            told.row.reports |= reports;
            self.left.untell = Some(notice);
            return;
        }
        let new = |state| Row::new(state, reports, self.s.clear_generation);
        let queued = has_cmid(&self.s.queue, &notice);
        if stored.is_none() && (queued || self.on_its_way(&notice)) {
            // It came with the session from the Hub, which kept no account of it.
            let mut row = new(NoticeState::Waiting);
            row.untold = true;
            self.s.notices.push(Told {
                notice: notice.clone(),
                row,
                joined: false,
            });
            self.left.untell = Some(notice);
            return;
        }
        let before = stored.unwrap_or_else(|| {
            // The Hub may have sent it.
            let known = self.accepted(&notice);
            new(if known {
                NoticeState::Unconfirmed
            } else {
                NoticeState::Withdrawn
            })
        });
        let row = Row {
            untold: true,
            reports: before.reports || reports,
            ..before
        };
        if stored != Some(row) {
            self.store(notice.clone(), row);
        }
        self.answer_untell(notice, row);
    }

    fn answer_untell(&mut self, notice: String, row: Row) {
        let answer = match row.state {
            NoticeState::Withdrawn | NoticeState::Dropped => Answer::Withdrawn,
            _ => Answer::Late,
        };
        self.answer(notice, answer, row.revision);
    }

    fn store(&mut self, notice: String, row: Row) {
        self.effects.push(Effect::Notice { notice, row });
    }

    fn changed(&mut self, notice: String, row: Row) {
        self.events.push(Event::NoticeChanged {
            notice,
            state: row.state,
            revision: row.revision,
            reports: row.reports,
        });
    }

    /// A notice whose turn seemed over never reached the agent.
    pub(super) fn reopen(&mut self, notice: Option<String>, stored: Option<Row>) {
        let (Some(notice), Some(row)) = (notice, stored) else {
            return;
        };
        if self.s.told(&notice).is_none() {
            self.s.notices.push(Told {
                notice,
                row,
                joined: false,
            });
        }
    }

    /// Take out of the queue what must not be told any more. A steer holds its
    /// row until it is known whether the agent has it.
    pub(super) fn drop_unwanted(&mut self) {
        let mut any = false;
        while let Some(at) = self
            .s
            .queue
            .iter()
            .position(|item| self.s.unwanted(item) && !self.s.is_steered(&item.id))
        {
            let notice = self.s.queue[at].cmid.clone().unwrap_or_default();
            if self.s.told(&notice).is_some_and(|told| !told.row.untold) {
                self.left.dropped.push(notice);
            }
            self.take_queued(at);
            any = true;
        }
        if any {
            self.drain_automatic();
        }
    }

    /// Where the notice is after this command.
    fn stands(&self, told: &Told) -> NoticeState {
        let its = |item: &&Item| item.cmid.as_ref() == Some(&told.notice);
        let sent = self.s.sent.as_ref().filter(|sent| its(&&sent.item));
        let has = |items: &[String]| items.contains(&told.notice);
        if let Some(sent) = sent {
            return match sent.stage {
                Stage::Leaving => NoticeState::Sending,
                Stage::Delivered => NoticeState::Sent { turn_over: false },
                Stage::Unconfirmed => NoticeState::Unconfirmed,
            };
        }
        if let Some(item) = self.s.queue.iter().find(its) {
            return if self.s.is_steered(&item.id) {
                NoticeState::Sending
            } else {
                NoticeState::Waiting
            };
        }
        if self.s.drafts.iter().any(|draft| its(&draft)) {
            return NoticeState::Unconfirmed;
        }
        // The next prompt may have left in the same command.
        if has(&self.left.over) {
            return NoticeState::Sent { turn_over: true };
        }
        if told.joined || has(&self.left.joined) {
            let turn_over = self.s.flight.free();
            return NoticeState::Sent { turn_over };
        }
        if has(&self.left.dropped) {
            return NoticeState::Dropped;
        }
        // Nothing takes one away that may have left.
        NoticeState::Withdrawn
    }

    /// Store and report what this command did to the notices.
    pub(super) fn settle_notices(&mut self, before: &State) {
        let untell = self.left.untell.take();
        for mut told in std::mem::take(&mut self.s.notices) {
            let state = self.stands(&told);
            told.joined |= self.left.joined.contains(&told.notice);
            let changed = state != told.row.state;
            if changed {
                told.row.state = state;
                told.row.revision += 1;
                told.row.from_seq = match state {
                    NoticeState::Sent { .. } => told.row.from_seq.or(self.left.from_seq),
                    _ => None,
                };
            }
            let answers = untell.as_ref() == Some(&told.notice);
            let taken_back = answers && state == NoticeState::Withdrawn;
            if changed && !taken_back {
                self.changed(told.notice.clone(), told.row);
            }
            if answers {
                self.answer_untell(told.notice.clone(), told.row);
            }
            let same = |old: &Told| old.notice == told.notice && old.row == told.row;
            if !before.notices.iter().any(same) {
                self.store(told.notice.clone(), told.row);
            }
            let on_its_way = self.on_its_way(&told.notice);
            let open = match state {
                NoticeState::Waiting | NoticeState::Sending => true,
                NoticeState::Sent { turn_over } => !turn_over,
                // Its Machine may still say what became of it.
                NoticeState::Unconfirmed => on_its_way,
                _ => false,
            };
            if open {
                self.s.notices.push(told);
            }
        }
    }
}
