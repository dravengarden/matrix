//! Questions that several readers of a [`Transcript`] ask.

use std::collections::HashSet;
use std::ops::ControlFlow;

use anyhow::{Context as _, Result};

use super::observed_sql as sql;
use super::transcripts::{Find, Kind, Order, Read, Row, Transcript, Within};
use super::{StorageBackend, Store};
use crate::agent_model::Event;

pub(super) const PROMPT: Kind = Kind::Update("user_message_chunk");
pub(super) const TURN_END: Kind = Kind::Event("turn_end");

const STEP_ROWS: usize = 256;
const STEP_BYTES: usize = 4 << 20;

impl Read {
    pub(super) fn seq(&self) -> u64 {
        match self {
            Self::Row(row) => row.seq,
            Self::Undecodable { seq, .. } => *seq,
        }
    }
}

impl Row {
    pub(super) fn text(&self, path: &str) -> Option<&str> {
        self.payload.pointer(path)?.as_str()
    }

    /// Delivery metadata retained in older transcripts and their audit projections.
    pub const LEGACY_DELIVERY_FIELD: &str = "cowboyDelivery";

    /// Whether this prompt went into a turn that was running.
    pub(super) fn steers(&self) -> bool {
        self.payload["update"]["_meta"][Self::LEGACY_DELIVERY_FIELD] == "current_turn"
    }
}

/// The event of a row, if this release can decode it.
pub(super) fn event(row: &Row) -> Option<Event> {
    serde::Deserialize::deserialize(&row.payload).ok()
}

/// When a prompt was handed over, to tell rows from before that.
pub(super) struct Claim {
    at_ms: i64,
    /// The prompts of the session that were handed over before it.
    earlier: HashSet<String>,
}

impl Claim {
    /// Nothing says when: any row may be later.
    pub(super) fn unknown() -> Self {
        Self {
            at_ms: 0,
            earlier: HashSet::new(),
        }
    }
}

impl Transcript<'_> {
    /// A row that this release cannot decode and that may be the echo of the
    /// prompt `cmid`: one that names it, and with `claim` one that names no
    /// prompt, unless it is older.
    ///
    /// A row is older when a prompt that was handed over before has its echo
    /// behind it, and its time does not say otherwise. The time alone proves
    /// nothing, because the clock may have been set back.
    pub(super) async fn unclear_echo(
        &mut self,
        cmid: &str,
        claim: Option<&Claim>,
    ) -> Result<Option<u64>> {
        if !self.in_ledger() {
            return Ok(None);
        }
        // Any row that names the prompt: a newer release may call it otherwise.
        // So no row but the echo of a prompt may carry its cmid.
        let named = Find {
            cmid: Some(cmid),
            ..Find::default()
        };
        for row in self.read(&named).await? {
            match row {
                Read::Row(row)
                    if event(&row).is_some()
                        && row.text("/update/sessionUpdate") == Some("user_message_chunk") => {}
                Read::Row(Row { seq, .. }) | Read::Undecodable { seq, .. } => {
                    return Ok(Some(seq));
                }
            }
        }
        let Some(claim) = claim else {
            return Ok(None);
        };
        let any = Find {
            kinds: &[PROMPT, Kind::Unknown],
            ..Find::default()
        };
        let labels = self.outline(&any).await?;
        let earlier = labels.iter().rev().find(|label| {
            label.update.as_deref() == Some("user_message_chunk")
                && (label.cmid.as_ref()).is_some_and(|cmid| claim.earlier.contains(cmid))
        });
        let earlier = earlier.map_or(0, |label| label.seq);
        for label in labels {
            if label.cmid.is_some() || (label.seq < earlier && label.at_ms < claim.at_ms) {
                continue;
            }
            let one = Find {
                range: label.seq..label.seq.saturating_add(1),
                ..Find::default()
            };
            let clear = match self.read(&one).await?.pop() {
                Some(Read::Row(row)) => event(&row).is_some(),
                Some(Read::Undecodable { .. }) => false,
                None => true,
            };
            if !clear {
                return Ok(Some(label.seq));
            }
        }
        Ok(None)
    }

    /// Show `visit` the rows of `find` in its order until it breaks, without
    /// holding more than a step of them. The limit and bytes of `find` do not
    /// count.
    pub(super) async fn each(
        &mut self,
        find: Find<'_>,
        mut visit: impl FnMut(&Row) -> ControlFlow<()>,
    ) -> Result<()> {
        let mut failed = None;
        self.each_read(find, |row| match row {
            Read::Row(row) => visit(&row),
            Read::Undecodable { error, .. } => {
                failed = Some(error);
                ControlFlow::Break(())
            }
        })
        .await?;
        failed.map_or(Ok(()), Err)
    }

    /// The same with the rows that this release cannot decode.
    pub(super) async fn each_read(
        &mut self,
        find: Find<'_>,
        mut visit: impl FnMut(Read) -> ControlFlow<()>,
    ) -> Result<()> {
        let mut step = Find {
            limit: STEP_ROWS,
            bytes: STEP_BYTES,
            ..find
        };
        loop {
            let rows = self.read(&step).await?;
            let Some(last) = rows.last().map(Read::seq) else {
                return Ok(());
            };
            match step.order {
                Order::Oldest => step.range.start = last.saturating_add(1),
                Order::Newest => step.range.end = last,
            }
            if rows.into_iter().any(|row| visit(row).is_break()) {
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
    /// The claim of `cmid` made at `at_ms`. A prompt without a recorded
    /// dispatch has no earlier ones, so any row may be later.
    ///
    /// A repeated dispatch moves the prompt to the end of the order, and prompts
    /// handed over since its first attempt become earlier ones. That is right
    /// only while an attempt before the last one has no echo. It holds for
    /// notices: all of them are claimed first, and a claim is released only when
    /// the prompt did not leave the Controller, or when the worker returned it
    /// unexecuted and no row may be its echo. Do not use this for prompts that
    /// may be repeated otherwise.
    pub(super) async fn claim(&self, session: &str, cmid: &str, at_ms: i64) -> Result<Claim> {
        let query = "SELECT cmid FROM prompt_dispatches WHERE session_id = $1 AND dispatch_seq < \
             (SELECT dispatch_seq FROM prompt_dispatches WHERE session_id = $1 AND cmid = $2)";
        let earlier: Vec<String> = match &self.backend {
            StorageBackend::Postgres(db) => {
                let query = sql::query_scalar(query).bind(session).bind(cmid);
                query.fetch_all(&db.pool).await
            }
            StorageBackend::Sqlite(db) => {
                let query = sql::query_scalar(query).bind(session).bind(cmid);
                query.fetch_all(&db.pool).await
            }
        }
        .context("read earlier dispatches")?;
        Ok(Claim {
            at_ms,
            earlier: earlier.into_iter().collect(),
        })
    }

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

    /// Whether the ledger keeps the transcript of this session.
    pub async fn transcript_moved(&self, session: &str) -> Result<bool> {
        let moved = self.moved_among(vec![session.to_owned()]).await?;
        Ok(!moved.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::super::transcripts::EVENT_KINDS;
    use super::*;

    #[test]
    fn every_kind_of_event_is_known() {
        // A new kind does not compile here: add it to `EVENT_KINDS`, too.
        let known = |event: &Event| match event {
            Event::Update { .. }
            | Event::PermissionRequest { .. }
            | Event::PermissionResolved { .. }
            | Event::Lifecycle { .. }
            | Event::TurnEnd { .. } => serde_json::to_value(event).unwrap()["kind"].clone(),
        };
        let content = serde_json::json!({"update": {}, "request_id": "r", "tool_call": {},
            "options": [], "status": "crashed", "stop_reason": "end_turn"});
        for kind in EVENT_KINDS {
            let mut event = content.clone();
            event["kind"] = kind.into();
            let event: Event = serde_json::from_value(event).unwrap();
            assert_eq!(known(&event), kind);
        }
    }
}
