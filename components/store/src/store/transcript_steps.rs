//! Questions that several readers of a [`Transcript`] ask.

use std::ops::ControlFlow;

use anyhow::{Context as _, Result};

use super::observed_sql as sql;
use super::transcripts::{Find, Kind, Order, Row, Transcript, Within};
use super::{StorageBackend, Store};

pub(super) const PROMPT: Kind = Kind::Update("user_message_chunk");
pub(super) const TURN_END: Kind = Kind::Event("turn_end");

const STEP_ROWS: usize = 256;
const STEP_BYTES: usize = 4 << 20;

impl Row {
    pub(super) fn text(&self, path: &str) -> Option<&str> {
        self.payload.pointer(path)?.as_str()
    }

    /// Whether this prompt went into a turn that was running.
    pub(super) fn steers(&self) -> bool {
        self.text("/update/_meta/cowboyDelivery") == Some("current_turn")
    }
}

impl Transcript<'_> {
    /// Show `visit` the rows of `find` in its order until it breaks, without
    /// holding more than a step of them. The limit and bytes of `find` do not
    /// count.
    pub(super) async fn each(
        &mut self,
        find: Find<'_>,
        mut visit: impl FnMut(&Row) -> ControlFlow<()>,
    ) -> Result<()> {
        let mut step = Find {
            limit: STEP_ROWS,
            bytes: STEP_BYTES,
            ..find
        };
        loop {
            let rows = self.find(&step).await?;
            let Some(last) = rows.last() else {
                return Ok(());
            };
            match step.order {
                Order::Oldest => step.range.start = last.seq.saturating_add(1),
                Order::Newest => step.range.end = last.seq,
            }
            if rows.iter().any(|row| visit(row).is_break()) {
                return Ok(());
            }
        }
    }

    /// The latest echo of the prompt `cmid`.
    pub(super) async fn latest_echo(&mut self, cmid: &str) -> Result<Option<u64>> {
        let latest = Find {
            kinds: &[PROMPT],
            cmid: Some(cmid),
            order: Order::Newest,
            limit: 1,
            ..Find::default()
        };
        Ok(self.outline(&latest).await?.pop().map(|row| row.seq))
    }

    /// The row that ends the turn of the prompt `cmid` echoed at `echo`: its
    /// end, or the next prompt that is not a steer.
    pub(super) async fn turn_boundary(&mut self, echo: u64, cmid: &str) -> Result<Option<Row>> {
        let later = Find {
            range: echo.saturating_add(1)..u64::MAX,
            kinds: &[TURN_END, PROMPT],
            ..Find::default()
        };
        let mut boundary = None;
        self.each(later, |row| {
            let ends = row.text("/kind") == Some("turn_end")
                || (row.text("/cmid").is_some_and(|other| other != cmid) && !row.steers());
            if !ends {
                return ControlFlow::Continue(());
            }
            boundary = Some(row.clone());
            ControlFlow::Break(())
        })
        .await?;
        Ok(boundary)
    }
}

/// Which agent of the session wrote a row: the first sequence and the number of
/// each, in order.
pub(super) struct Segments(pub(super) Vec<(i64, i32)>);

pub(super) const SEGMENTS: &str = "SELECT start_seq, agent_no FROM session_agent_segments \
     WHERE session_id = $1 ORDER BY start_seq";

impl Segments {
    pub(super) fn agent(&self, seq: u64) -> i32 {
        let begun = |(start, _): &(i64, i32)| u64::try_from(*start).unwrap_or(0) <= seq;
        let index = self.0.partition_point(begun).checked_sub(1);
        index.map_or(1, |index| self.0[index].1)
    }
}

impl Store {
    pub(super) async fn agent_segments(&self, session_id: &str) -> Result<Segments> {
        let segments = match &self.backend {
            StorageBackend::Postgres(db) => {
                let query = sql::query_as(SEGMENTS).bind(session_id);
                query.fetch_all(&db.pool).await
            }
            StorageBackend::Sqlite(db) => {
                let query = sql::query_as(SEGMENTS).bind(session_id);
                query.fetch_all(&db.pool).await
            }
        };
        Ok(Segments(segments.context("read agent segments")?))
    }

    /// Which of the sessions a transaction of the main Store cannot read. Others
    /// may move right after the answer.
    pub(super) async fn moved_among(&self, sessions: Vec<String>) -> Result<Vec<String>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(Vec::new());
        };
        let mut connection = sql::acquire(&db.pool).await?;
        let mut moved = Vec::new();
        for session in sessions {
            let rows = Self::transcript_in(&mut *connection, &session).await?;
            if matches!(rows, Within::Moved) {
                moved.push(session);
            }
        }
        Ok(moved)
    }

    pub(super) async fn transcript_moved(&self, session: &str) -> Result<bool> {
        let moved = self.moved_among(vec![session.to_owned()]).await?;
        Ok(!moved.is_empty())
    }
}
