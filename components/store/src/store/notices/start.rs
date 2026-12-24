//! What a start does about the notices before anything may settle or send one.
use std::{path::Path, pin::Pin, sync::Arc};

use anyhow::{Context as _, Result, ensure};
use tokio::sync::watch;

use super::{
    handoffs::Handoff,
    ledger::{self as rows, NoticeTables, Open},
    rules::{Answers, Notice, Question, Step},
    watches,
};
use crate::{
    actor_ledger::Ledger,
    ledger_format,
    store::{
        Store,
        ledger_place::{Commands, Place, Places},
    },
};

pub type Said<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// What the recovery has decided about an open notice.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    /// The transcript or the lost claim says what became of it. Nothing is sent.
    Is { notice: Notice },
    /// No worker ever got it, so the session is told now.
    Tell { text: String, clear_generation: u64 },
}

/// Rows of the transcript of a session, for its notices.
#[derive(Clone, Debug, Default)]
pub struct Page {
    pub from: u64,
    pub next: u64,
    pub steps: Vec<Step>,
    pub known: Answers,
    /// Their turn was over before these rows were read, and there is no row behind
    /// them.
    pub over: Vec<String>,
}

/// Whether the notices are settled by a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Followed {
    Done,
    /// Not yet: the transcript has to answer these first.
    Ask(Vec<Question>),
    /// Not yet: they need the rows from here on.
    Behind(u64),
}

/// The actors `notices:<session>` in the open Home.
pub trait NoticeCommands: Send + Sync {
    /// False if the notice is not as `open` says any more. Nothing changes then.
    fn decide<'a>(&'a self, open: &'a Open, verdict: Verdict) -> Said<'a, bool>;
    /// The conversation was cleared, and has this generation now.
    fn clear<'a>(&'a self, session: &'a str, generation: u64) -> Said<'a, ()>;
    /// Settle its notices by the next rows of its transcript. Sends nothing.
    fn follow<'a>(&'a self, session: &'a str, page: Page) -> Said<'a, Followed>;
    /// Say something about a watch of this session.
    fn watch<'a>(&'a self, session: &'a str, command: watches::Command) -> Said<'a, ()>;
    /// Another session took over, or this one is to be purged. False while something
    /// is still on its way: ask again.
    fn handoff<'a>(&'a self, session: &'a str, handoff: Handoff) -> Said<'a, bool>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    /// Nobody has asked yet.
    New,
    Held,
    /// This process may settle and send notices.
    Open,
}

pub(in crate::store) struct Notices {
    pub(super) place: Place<NoticeTables>,
    start: watch::Sender<Start>,
    commands: Commands<dyn NoticeCommands>,
    pub(super) rows: super::follow::NewRows,
}

impl Default for Notices {
    fn default() -> Self {
        Self {
            place: Place::default(),
            start: watch::Sender::new(Start::New),
            commands: Commands::default(),
            rows: super::follow::NewRows::default(),
        }
    }
}

impl Notices {
    pub(super) fn connect(&self, commands: Arc<dyn NoticeCommands>) {
        self.commands.set(commands);
        self.rows.follow(true);
    }

    /// Whether they may go on. From the first yes on, nothing holds them.
    fn go_on(&self) -> bool {
        self.start.send_if_modified(|start| {
            let first = *start == Start::New;
            if first {
                *start = Start::Open;
            }
            first
        });
        *self.start.borrow() == Start::Open
    }
}

/// As long as it lives, this process hands out no notice, and settles none that it
/// finds.
pub struct NoticeHold(Arc<Places>);

impl NoticeHold {
    pub(super) fn is_of(&self, store: &Store) -> bool {
        Arc::ptr_eq(&self.0, &store.moved)
    }
}

impl Drop for NoticeHold {
    fn drop(&mut self) {
        self.0.notices.start.send_replace(Start::Open);
    }
}

impl Store {
    /// Hold the notices until the Home is open and has them. Before anything else
    /// that starts.
    ///
    /// # Errors
    /// When something in this process may already have one in hand.
    pub fn hold_notices(&self) -> Result<NoticeHold> {
        let held = self.moved.notices.start.send_if_modified(|start| {
            let new = *start == Start::New;
            if new {
                *start = Start::Held;
            }
            new
        });
        ensure!(held, "notices move only while the Controller starts");
        Ok(NoticeHold(Arc::clone(&self.moved)))
    }

    /// The hold of a start, in a test whose Controller runs already.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn hold_notices_late(&self) -> NoticeHold {
        self.moved.notices.start.send_replace(Start::Held);
        NoticeHold(Arc::clone(&self.moved))
    }

    /// The hold for a start that moves the notices, or finds them in a Home that is
    /// not open yet. `None`, and nothing waits, as long as this release must not write
    /// them. `floor` is the host's record of its ledger reader floor.
    ///
    /// # Errors
    /// Like `hold_notices`.
    pub async fn hold_notices_at_start(&self, floor: Option<&Path>) -> Result<Option<NoticeHold>> {
        let main = matches!(self.notices_tell_themselves().await, Ok(false));
        let reads = floor.map_or(0, ledger_format::reader_floor);
        let moves = |format| ledger_format::WRITES.contains(format) && reads >= *format;
        if main && !ledger_format::NOTICE_WRITERS.iter().all(moves) {
            return Ok(None);
        }
        self.hold_notices().map(Some)
    }

    /// Whether a notice may be handed out or settled now.
    #[must_use]
    pub fn notices_go_on(&self) -> bool {
        self.moved.notices.go_on()
    }

    /// Wait until they may.
    pub async fn notices_ready(&self) {
        if !self.moved.notices.go_on() {
            let mut start = self.moved.notices.start.subscribe();
            // The sender lives as long as this Store.
            let _ = start.wait_for(|start| *start == Start::Open).await;
        }
    }

    /// Whether the actors have the notices. Those of subagents and swarms stay.
    ///
    /// # Errors
    /// When they are lost or cannot be read.
    pub async fn notices_tell_themselves(&self) -> Result<bool> {
        Ok(self.stay::<NoticeTables>().await?.home().is_some())
    }

    /// Give the notices the open Home, whose actors change them once they have moved.
    ///
    /// # Errors
    /// When they are lost, or either place cannot be read.
    pub async fn connect_notices(
        &self,
        ledger: &Ledger,
        commands: Arc<dyn NoticeCommands>,
    ) -> Result<()> {
        self.moved.notices.connect(commands);
        self.connect_domain::<NoticeTables>(ledger).await
    }

    /// # Errors
    /// When the Home is not open.
    pub fn notice_commands(&self) -> Result<Arc<dyn NoticeCommands>> {
        self.moved.notices.commands.get()
    }

    /// The open notices of the last Controller that nobody has decided about.
    ///
    /// # Errors
    /// When the ledger does not have the notices or cannot be read.
    pub async fn left_notices(&self) -> Result<Vec<Open>> {
        let stay = self.stay::<NoticeTables>().await?;
        let home = stay.home().context("the notices are not in the ledger")?;
        home.read::<NoticeTables, _>(rows::left).await
    }

    /// Whether the ledger has this one, and its copy in the Hub is of no use.
    ///
    /// # Errors
    /// When the ledger does not have the notices or cannot be read.
    pub async fn notice_past_the_hub(&self, session: &str, delivery: &str) -> Result<bool> {
        let stay = self.stay::<NoticeTables>().await?;
        let home = stay.home().context("the notices are not in the ledger")?;
        let of = (session.to_owned(), delivery.to_owned());
        home.read::<NoticeTables, _>(move |db| rows::past_the_hub(db, &of.0, &of.1))
            .await
    }
}
