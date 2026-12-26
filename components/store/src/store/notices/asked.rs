//! The request to move all work into the Home ledger, or back. Only a person on the
//! host makes one, and only a start carries it out, before anything of this process
//! has any work in hand. Without a request nothing moves, whatever this release and
//! the host allow. It never stops, holds or cancels work to get its chance.
use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};

use super::start::NoticeHold;
#[cfg(any(test, feature = "test-support"))]
use crate::store::preferences::faults;
use crate::{
    actor_ledger::Ledger,
    ledger_format,
    store::{DomainPlace, Store},
};

/// The note, beside the marks of what has moved.
const NOTE: &str = "work.asked";
/// Each start within a day tries it.
pub const VALID_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// The next start tries it, unless it has run out by then.
    Waiting,
    /// A start is trying, or has ended while it did.
    Trying,
    /// A start ended during its try. No start tries again by itself.
    Stopped,
    /// Its day is over, and `reason` is what the last try said.
    Expired,
    Withdrawn,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub to: DomainPlace,
    pub step: Step,
    pub asked_at_ms: i64,
    pub until_ms: i64,
    /// How many starts have tried it.
    pub tries: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried_at_ms: Option<i64>,
    /// Why the last try moved nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Asked {
    /// As it is at this time.
    fn at(mut self, now_ms: i64) -> Self {
        // A clock that went back does not make it last longer.
        let valid = (self.asked_at_ms..self.until_ms).contains(&now_ms);
        if self.step == Step::Waiting && !valid {
            self.step = Step::Expired;
            let why = self.reason.take();
            self.reason = Some(why.unwrap_or_else(|| "no start came in time".into()));
        }
        self
    }
}

impl Store {
    /// Whether this release may write the work into the ledger, and the host refuses
    /// every release that cannot read it.
    pub(super) fn may_move_work(&self, floor: Option<&Path>) -> bool {
        let reads = floor.map_or(0, ledger_format::reader_floor);
        let writes = self.moved.writes();
        let may = |format: &u32| writes.contains(format) && reads >= *format;
        ledger_format::NOTICE_WRITERS.iter().all(may)
    }

    /// Where the work is, if all of it is in one place.
    pub async fn work_place(&self) -> DomainPlace {
        let places = self.notice_places().await.map(|(_, place)| place);
        if places.iter().all(|place| *place == places[0]) {
            places[0]
        } else {
            DomainPlace::Unreadable
        }
    }

    /// What was asked for last, and what became of it.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn work_asked(&self) -> Result<Option<Asked>> {
        let note = self.mark(NOTE).await?;
        let asked: Option<Asked> = note
            .map(|text| serde_json::from_str(&text).context("the note of the move of the work"))
            .transpose()?;
        Ok(asked.map(|asked| asked.at(now_ms())))
    }

    async fn note_work(&self, asked: &Asked) -> Result<()> {
        self.set_mark(NOTE, Some(&serde_json::to_string(asked)?))
            .await
    }

    pub(super) async fn work_is_asked_for(&self) -> Result<bool> {
        let asked = self.work_asked().await?;
        // One that is `Trying` cut a start off, which this one has to note.
        Ok(asked.is_some_and(|asked| matches!(asked.step, Step::Waiting | Step::Trying)))
    }

    /// Ask the starts of the next day to move the work there. It moves nothing now.
    /// Asking for the place where it is withdraws what was asked.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow the
    /// ledger. When the Hub still has a session. Work that is open does not refuse it,
    /// because it may be over at the next start.
    pub async fn ask_work(&self, to: DomainPlace, floor: Option<&Path>) -> Result<()> {
        ensure!(
            matches!(to, DomainPlace::Main | DomainPlace::Home),
            "the work cannot be asked to go there"
        );
        let place = self.work_place().await;
        ensure!(
            matches!(place, DomainPlace::Main | DomainPlace::Home),
            "the work is not in one place that can be read"
        );
        if place == to {
            if let Some(mut asked) = self.work_asked().await?
                && matches!(asked.step, Step::Waiting | Step::Stopped)
            {
                asked.step = Step::Withdrawn;
                self.note_work(&asked).await?;
                tracing::info!(?asked, "the request to move the work was withdrawn");
            }
            return Ok(());
        }
        if to == DomainPlace::Home {
            ensure!(self.may_move_work(floor), "rollback_release_unverified");
            self.no_session_in_the_hub().await?;
        }
        let now = now_ms();
        let asked = Asked {
            to,
            step: Step::Waiting,
            asked_at_ms: now,
            until_ms: now + VALID_MS,
            tries: 0,
            tried_at_ms: None,
            reason: None,
        };
        self.note_work(&asked).await?;
        tracing::info!(?asked, "the next start tries to move the work");
        Ok(())
    }

    /// Do what was asked, while `hold` keeps this process from any work. It never
    /// fails the start.
    pub async fn move_asked_work(
        &self,
        hold: &NoticeHold,
        home: &Path,
        ledger: &Ledger,
        floor: Option<&Path>,
    ) {
        let tried = self.try_asked_work(hold, home, ledger, floor).await;
        if let Err(error) = tried {
            let error = format!("{error:#}");
            tracing::error!(%error, "what became of the move of the work is not noted");
        }
    }

    async fn try_asked_work(
        &self,
        hold: &NoticeHold,
        home: &Path,
        ledger: &Ledger,
        floor: Option<&Path>,
    ) -> Result<()> {
        let Some(mut asked) = self.work_asked().await? else {
            return Ok(());
        };
        let there = self.work_place().await == asked.to;
        match asked.step {
            Step::Waiting => {}
            // The commit was done, and its start ended before this note.
            Step::Trying if there => {}
            Step::Trying => {
                asked.step = Step::Stopped;
                asked.reason = Some("the start ended during the move; ask again".into());
                self.note_work(&asked).await?;
                tracing::error!(?asked, "the work was not moved");
                return Ok(());
            }
            Step::Expired | Step::Stopped | Step::Withdrawn | Step::Done => {
                return self.note_work(&asked).await;
            }
        }
        if !there {
            asked.step = Step::Trying;
            asked.tries += 1;
            asked.tried_at_ms = Some(now_ms());
            // Without this note a failing start could follow another for a day.
            self.note_work(&asked).await?;
            #[cfg(any(test, feature = "test-support"))]
            faults::hit("after the note")?;
            let moved = match (asked.to, floor) {
                (DomainPlace::Main, _) => self.return_work(hold, ledger).await,
                (_, Some(floor)) => self.move_notices(hold, home, ledger, floor).await,
                (_, None) => Err(anyhow::anyhow!("rollback_release_unverified")),
            };
            asked.reason = moved.err().map(|error| format!("{error:#}"));
        }
        // An error is not always a no: the ledger tells where it is.
        if self.work_place().await == asked.to {
            asked.step = Step::Done;
            asked.reason = None;
        } else {
            asked.step = Step::Waiting;
        }
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("before the answer is noted")?;
        self.note_work(&asked).await?;
        tracing::info!(?asked, "a start has tried to move the work");
        Ok(())
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Store {
    /// Go on as the first release that may write the work into the ledger.
    pub fn may_write_work_for_test(&self) {
        self.moved.write_work();
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
#[path = "asked_tests.rs"]
mod tests;
