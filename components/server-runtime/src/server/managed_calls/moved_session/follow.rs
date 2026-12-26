//! The lease and the notice of a work follow its rows in the main Store. This may
//! run at any time and as often as anybody likes: nothing here starts work, and a
//! session takes each notice once, by its ID.
use std::collections::HashSet;

use anyhow::Result;
use parking_lot::Mutex;

use super::{Desk, Told, end, keep, lease, notice_state, tell};
use crate::{
    matrix_session_rules::work::{Command, LeaseState, NoticeSource, NoticeState, Work},
    store::Store,
};

/// What the main Store has of a work.
pub enum Row {
    /// Nothing was recorded, so nothing has started.
    Missing,
    Open,
    Over {
        /// Nothing that it started is left.
        clean: bool,
        /// Has no end yet.
        notice: Option<Waiting>,
    },
}

/// A notice for the session.
pub struct Waiting {
    pub id: String,
    pub text: String,
    pub source: NoticeSource,
    pub clear_generation: Option<u64>,
}

/// Knows which notices nobody has to look at any more.
#[derive(Default)]
pub struct Follower(Mutex<HashSet<String>>);

impl Follower {
    /// `stored` waits until all output of the session that the Controller has is
    /// stored. After an error the same call goes on.
    ///
    /// # Errors
    /// When the session or the Store does not answer.
    pub async fn follow(
        &self,
        desk: &impl Desk,
        store: &Store,
        (session, work): (&str, &Work),
        row: Row,
        stored: impl AsyncFnOnce() -> Result<()>,
    ) -> Result<()> {
        let held = lease(desk, session, work).await?;
        let open = !matches!(held, LeaseState::Ended | LeaseState::Unknown);
        let (clean, notice) = match row {
            Row::Open if held == LeaseState::Granted => {
                // If it is over already, whoever recorded the work does not start it.
                return keep(desk, work, &[session]).await.map(drop);
            }
            Row::Open => return Ok(()),
            Row::Missing => (true, None),
            Row::Over { clean, notice } => (clean, notice),
        };
        if let Some(notice) = notice {
            let ends = (clean && open).then(|| work.clone());
            // Its lease keeps the session until the notice is there.
            if !(self.tell(desk, store, session, notice, ends, stored)).await? {
                return Ok(());
            }
        }
        match lease(desk, session, work).await? {
            LeaseState::Ended | LeaseState::Unknown => Ok(()),
            _ if clean => end(desk, work, &[session]).await,
            LeaseState::Cleanup => Ok(()),
            _ => desk
                .give(session, Command::Cleanup { work: work.clone() })
                .await
                .map(drop),
        }
    }

    /// Only the notice. `ends`: the work that is over with it. `false`: the session
    /// takes it later.
    ///
    /// # Errors
    /// When the session or the Store does not answer.
    pub async fn tell(
        &self,
        desk: &impl Desk,
        store: &Store,
        session: &str,
        notice: Waiting,
        ends: Option<Work>,
        stored: impl AsyncFnOnce() -> Result<()>,
    ) -> Result<bool> {
        let id = notice.id.clone();
        let known = self.0.lock().contains(&id);
        if known {
            // It waits again if its session heard later that it never arrived.
            let row = store.told_row(session, &id).await?;
            if !row.is_some_and(|row| row.waits()) {
                return Ok(true);
            }
            self.0.lock().remove(&id);
        }
        if notice_state(desk, session, &id).await? == (NoticeState::Sent { turn_over: true }) {
            stored().await?;
        }
        let command = Command::Tell {
            notice: notice.id,
            text: notice.text,
            source: notice.source,
            clear_generation: notice.clear_generation,
            ends,
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        match tell(desk, store, session, command, now_ms).await? {
            Told::Later => return Ok(false),
            Told::Queued => {}
            Told::Over => _ = self.0.lock().insert(id),
        }
        Ok(true)
    }
}
