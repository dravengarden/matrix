//! What a start does about the notices before anything may settle or send one.
use std::{
    pin::Pin,
    sync::{Arc, PoisonError, RwLock},
};

use anyhow::{Context as _, Result, ensure};
use tokio::sync::watch;

use super::{
    ledger::{self as rows, NoticeTables, Open},
    rules::Notice,
};
use crate::{
    actor_ledger::Ledger,
    store::{
        Store,
        ledger_place::{Place, Places},
    },
};

type Said<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// What the recovery has decided about an open notice.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    /// The transcript or the lost claim says what became of it. Nothing is sent.
    Is { notice: Notice },
    /// No worker ever got it, so the session is told now.
    Tell { text: String, clear_generation: u64 },
}

/// The actors `notices:<session>` in the open Home.
pub trait NoticeCommands: Send + Sync {
    /// False if the notice is not as `open` says any more. Nothing changes then.
    fn decide<'a>(&'a self, open: &'a Open, verdict: Verdict) -> Said<'a, bool>;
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
    /// Set at each opening of a Home.
    commands: RwLock<Option<Arc<dyn NoticeCommands>>>,
}

impl Default for Notices {
    fn default() -> Self {
        Self {
            place: Place::default(),
            start: watch::Sender::new(Start::New),
            commands: RwLock::default(),
        }
    }
}

impl Notices {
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
        let mut known = (self.moved.notices.commands.write()).unwrap_or_else(PoisonError::into_inner);
        *known = Some(commands);
        drop(known);
        self.connect_domain::<NoticeTables>(ledger).await
    }

    /// # Errors
    /// When the Home is not open.
    pub fn notice_commands(&self) -> Result<Arc<dyn NoticeCommands>> {
        let commands = self.moved.notices.commands.read();
        let commands = commands.unwrap_or_else(PoisonError::into_inner).clone();
        commands.context("the Home is not open")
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

    /// Whether the ledger has this one, with nothing left to decide.
    ///
    /// # Errors
    /// When the ledger does not have the notices or cannot be read.
    pub async fn notice_decided(&self, session: &str, delivery: &str) -> Result<bool> {
        let stay = self.stay::<NoticeTables>().await?;
        let home = stay.home().context("the notices are not in the ledger")?;
        let of = (session.to_owned(), delivery.to_owned());
        home.read::<NoticeTables, _>(move |db| rows::decided(db, &of.0, &of.1))
            .await
    }
}
