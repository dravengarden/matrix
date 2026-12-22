//! Questions that several readers of a [`Transcript`] ask.

use std::ops::ControlFlow;

use anyhow::Result;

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

impl Store {
    /// Whether a transaction of the main Store cannot read this session. It
    /// may move right after the answer.
    pub(super) async fn transcript_moved(&self, session: &str) -> Result<bool> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(false);
        };
        let mut connection = sql::acquire(&db.pool).await?;
        let rows = Self::transcript_in(&mut *connection, session).await?;
        Ok(matches!(rows, Within::Moved))
    }
}
