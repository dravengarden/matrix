//! Rows of a transcript settle the notices in the ledger. In the main Store the
//! commit of the rows does that itself. Here a loop does it after the commit, and
//! begins again at the row where the actor is. Nothing here sends anything.
use std::{
    collections::BTreeSet,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use futures::future::BoxFuture;
use tokio::sync::{Notify, watch};

use super::{
    ledger::{self as rows, NoticeTables},
    rules::{Answers, Step},
    start::{Followed, Page},
};
use crate::{model::Envelope, store::Store};

/// A turn may be over without a new row, and only the actor knows it then.
const LOOK: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(1);

/// Waits until everything that the Hub had to store for this session is stored.
pub type Stored<'a> = dyn Fn(String) -> BoxFuture<'static, Result<()>> + Send + Sync + 'a;

/// The sessions with stored rows that nobody has read to their actors yet.
#[derive(Default)]
pub(in crate::store) struct NewRows {
    followed: AtomicBool,
    sessions: Mutex<BTreeSet<String>>,
    some: Notify,
}

impl NewRows {
    /// While nobody follows, nothing is kept.
    pub(super) fn follow(&self, follow: bool) {
        self.followed.store(follow, Ordering::Release);
        if !follow {
            self.take();
        }
    }

    fn add(&self, sessions: impl IntoIterator<Item = String>) {
        let mut waiting = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.extend(sessions);
        if !waiting.is_empty() {
            self.some.notify_one();
        }
    }

    fn take(&self) -> BTreeSet<String> {
        std::mem::take(&mut *self.sessions.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Store {
    /// After the commit of these events, which waits for nobody.
    pub(in crate::store) fn note_rows_for_notices(&self, events: &[Envelope]) {
        let new = &self.moved.notices.rows;
        if new.followed.load(Ordering::Acquire) {
            let settle = events.iter().filter(|event| Step::of(event).is_some());
            new.add(settle.map(|event| event.session_id.clone()));
        }
    }

    /// Settle the notices of a moved session by its rows from `from` on, wherever
    /// the notices are. A repeat changes nothing, and nothing is sent.
    ///
    /// # Errors
    /// When the transcript or the actor cannot be reached. Then the caller begins at
    /// the same row again.
    pub async fn settle_notices_by_rows(&self, session: &str, from: u64) -> Result<()> {
        // Those of subagents and swarms are in the main Store, wherever the others are.
        self.project_moved_notices(session, from).await?;
        if self.notices_tell_themselves().await? {
            // The Hub may still have rows to store, so nothing ends for want of a row.
            self.follow_notices_from(session, Some(from), None).await?;
        }
        Ok(())
    }

    /// Read the transcript of a session to the actor of its notices, to the end.
    /// Without `from`, the actor says which rows it still needs. Only with `stored`
    /// may a notice end because its echo is missing: the report that a turn is over can
    /// be earlier than the rows of that turn.
    async fn follow_notices_from(
        &self,
        session: &str,
        from: Option<u64>,
        stored: Option<&Stored<'_>>,
    ) -> Result<()> {
        // What was told before a Clear does not belong to the rows after it.
        self.finish_work_clears(Some(session)).await?;
        let mut over = {
            let stay = self.stay::<NoticeTables>().await?;
            let home = stay.home().context("the notices are not in the ledger")?;
            let of = session.to_owned();
            let all = home.read::<NoticeTables, _>(move |db| rows::following(db, &of));
            let all = all.await?.into_iter();
            all.filter(|entry| entry.turn_over)
                .map(|entry| entry.id)
                .collect::<Vec<_>>()
        };
        match stored {
            Some(stored) if !over.is_empty() => stored(session.to_owned()).await?,
            Some(_) => {}
            None => over.clear(),
        }
        let commands = self.notice_commands()?;
        let mut from = match from {
            Some(from) => from,
            None => self.end_of_notice_rows(session).await?,
        };
        loop {
            let page = self.notice_steps(session, from).await?;
            let mut known = Answers::new();
            let next = loop {
                let part = Page {
                    from,
                    next: page.next,
                    steps: page.steps.clone(),
                    known: known.clone(),
                    over: if page.end { over.clone() } else { Vec::new() },
                };
                match commands.follow(session, part).await? {
                    Followed::Done => break page.next,
                    Followed::Ask(questions) => {
                        let answers = self.answer_notice_questions(session, &questions);
                        known.extend(answers.await?);
                    }
                    Followed::Behind(earlier) => {
                        ensure!(earlier < from, "no row is missing before {from}");
                        break earlier;
                    }
                }
            };
            if page.end && next >= from {
                return Ok(());
            }
            from = next;
        }
    }

    /// The sessions whose open notices may be settled without a new row: all of them
    /// at a start, and later those whose turn is over.
    async fn notices_to_look_at(&self, start: bool) -> Result<Vec<String>> {
        let stay = self.stay::<NoticeTables>().await?;
        let home = stay.home().context("the notices are not in the ledger")?;
        home.read::<NoticeTables, _>(move |db| rows::to_look_at(db, start))
            .await
    }

    /// Until `stop`, settle the notices in the ledger by the rows that the main Store
    /// and the ledger get. Begins after the Home was connected. Does nothing while the
    /// main Store has the notices, because they only move before that.
    pub async fn follow_moved_notices(&self, mut stop: watch::Receiver<bool>, stored: &Stored<'_>) {
        if matches!(self.notices_tell_themselves().await, Ok(false)) {
            return self.moved.notices.rows.follow(false);
        }
        let new = &self.moved.notices.rows;
        let (mut start, mut wait) = (true, RETRY);
        loop {
            let failed = self.follow_new_rows(&mut start, stored).await;
            wait = if failed { (wait * 2).min(LOOK) } else { RETRY };
            let news = async {
                if failed {
                    tokio::time::sleep(wait).await;
                } else {
                    let _ = tokio::time::timeout(LOOK, new.some.notified()).await;
                }
            };
            tokio::select! {
                _ = stop.wait_for(|stop| *stop) => return,
                () = news => {}
            }
        }
    }

    /// Whether some of them have to be tried again.
    async fn follow_new_rows(&self, start: &mut bool, stored: &Stored<'_>) -> bool {
        let new = &self.moved.notices.rows;
        let mut failed = false;
        match self.notices_to_look_at(*start).await {
            Ok(sessions) => {
                new.add(sessions);
                *start = false;
            }
            Err(error) => {
                failed = true;
                tracing::warn!(error = format!("{error:#}"), "notices cannot be read");
            }
        }
        for session in new.take() {
            if let Err(error) = self.follow_notices_from(&session, None, Some(stored)).await {
                failed = true;
                let error = format!("{error:#}");
                tracing::warn!(session, error, "notices wait for a transcript");
                new.add([session]);
            }
        }
        failed
    }
}
