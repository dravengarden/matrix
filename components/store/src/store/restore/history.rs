//! What a start needs to know about a transcript, for the sessions that have
//! moved to the ledger. The others keep their indexed queries of `events`.

use anyhow::{Context as _, Result};

use super::{FORK_ORIGIN, RestoreIndexRow, RestoreTail, Status, Store};
use crate::context_rollover::{AGENT_SWITCH_UPDATE, CLEAR_UPDATE, MARKER};
use crate::model::{HOT_TAIL, HOT_TAIL_MAX_BYTES, NON_ACTIVITY_SESSION_UPDATES};
use crate::provider_behavior::PROVIDER_AUTH_REQUIRED_PREFIX;
use crate::store::transcripts::{Find, Kind, Order, Row, Transcript};

/// The transcript of a moved session cannot be read now. Nothing else can stand
/// in for it: the old rows are not the transcript any more.
#[derive(Debug, Clone, Copy)]
pub struct TranscriptUnavailable;

impl std::fmt::Display for TranscriptUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the session's history cannot be read from the ledger")
    }
}

impl std::error::Error for TranscriptUnavailable {}

/// The part of a [`RestoreIndexRow`] that comes from the transcript.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoreHistory {
    pub event_count: u64,
    pub next_seq: u64,
    pub last_event_at_ms: Option<i64>,
    pub context_marker: Option<String>,
    /// A row without activity that still speaks against an unused session. Not
    /// asked when there is activity.
    pub turn_control_evidence: bool,
    pub awaiting_provider_recovery: bool,
    pub first_event_seq: Option<u64>,
    pub last_event_seq: Option<u64>,
}

impl RestoreHistory {
    /// See [`RestoreIndexRow::context_has_user_message`].
    #[must_use]
    pub fn context_has_user_message(&self) -> bool {
        matches!(self.context_marker.as_deref(), Some(PROMPT | FORK_ORIGIN))
    }

    /// See [`RestoreIndexRow::startup_history_only`].
    #[must_use]
    pub fn startup_history_only(&self, status: Status, checkpoint: Option<u64>) -> bool {
        if self.last_event_at_ms.is_some()
            || self.turn_control_evidence
            || matches!(status, Status::Busy | Status::Interrupted)
        {
            return false;
        }
        if checkpoint == Some(self.next_seq) {
            return true;
        }
        if self.event_count == 0 {
            return self.next_seq == 0;
        }
        let (Some(first), Some(last)) = (self.first_event_seq, self.last_event_seq) else {
            return false;
        };
        last.checked_add(1) == Some(self.next_seq)
            && last.checked_sub(first).and_then(|span| span.checked_add(1))
                == Some(self.event_count)
            && (first == 0
                || checkpoint.is_some_and(|through| through >= first && through <= self.next_seq))
    }
}

impl RestoreIndexRow {
    pub(super) fn history(&self) -> RestoreHistory {
        RestoreHistory {
            event_count: self.event_count,
            next_seq: self.next_seq,
            last_event_at_ms: self.last_event_at_ms,
            context_marker: self.context_marker.clone(),
            turn_control_evidence: self.turn_control_evidence,
            awaiting_provider_recovery: self.awaiting_provider_recovery,
            first_event_seq: self.first_event_seq,
            last_event_seq: self.last_event_seq,
        }
    }

    fn learn(&mut self, history: RestoreHistory) {
        self.event_count = history.event_count;
        self.next_seq = history.next_seq;
        self.last_event_at_ms = history.last_event_at_ms;
        self.context_marker = history.context_marker;
        self.turn_control_evidence = history.turn_control_evidence;
        self.awaiting_provider_recovery = history.awaiting_provider_recovery;
        self.first_event_seq = history.first_event_seq;
        self.last_event_seq = history.last_event_seq;
    }
}

const PROMPT: &str = "user_message_chunk";
/// The rows that begin a native context, or show that one is in use.
const CONTEXT: &[Kind] = &[
    Kind::Update(PROMPT),
    Kind::Update(FORK_ORIGIN),
    Kind::Update(CLEAR_UPDATE),
    Kind::Update(MARKER),
    Kind::Update(AGENT_SWITCH_UPDATE),
];
/// How many rows one step reads while it looks for a certain one.
const STEP: usize = 256;

fn text<'a>(row: &'a Row, path: &str) -> Option<&'a str> {
    row.payload
        .pointer(path)
        .and_then(serde_json::Value::as_str)
}

impl Transcript<'_> {
    /// The newest row of these kinds of which `says` tells something.
    async fn newest<T>(
        &mut self,
        kinds: &[Kind],
        says: impl Fn(&Row) -> Option<T>,
    ) -> Result<Option<T>> {
        let mut before = u64::MAX;
        loop {
            let step = Find {
                range: 0..before,
                kinds,
                order: Order::Newest,
                limit: STEP,
                bytes: HOT_TAIL_MAX_BYTES,
                ..Find::default()
            };
            let rows = self.find(&step).await?;
            let Some(oldest) = rows.last() else {
                return Ok(None);
            };
            before = oldest.seq;
            if let Some(found) = rows.iter().find_map(&says) {
                return Ok(Some(found));
            }
        }
    }

    /// When somebody last used the session, and whether a row of another kind
    /// than the known ones came after that.
    async fn last_activity(&mut self) -> Result<(Option<i64>, bool)> {
        let (mut before, mut unknown) = (u64::MAX, false);
        loop {
            let step = Find {
                range: 0..before,
                order: Order::Newest,
                limit: STEP,
                ..Find::default()
            };
            let rows = self.outline(&step).await?;
            let Some(oldest) = rows.last() else {
                return Ok((None, unknown));
            };
            before = oldest.seq;
            for row in &rows {
                let named = |name: &Option<String>| name.clone().filter(|name| !name.is_empty());
                match (named(&row.event).as_deref(), named(&row.update).as_deref()) {
                    (Some("lifecycle"), _) => {}
                    (None, _) | (Some("update"), None) => unknown = true,
                    (Some("update"), Some(kind))
                        if NON_ACTIVITY_SESSION_UPDATES.contains(&kind) => {}
                    _ => return Ok((Some(row.at_ms), unknown)),
                }
            }
        }
    }

    pub(super) async fn history_at_start(&mut self, next_seq: u64) -> Result<RestoreHistory> {
        let bounds = self.bounds(0..u64::MAX).await?;
        let (last_event_at_ms, unknown) = self.last_activity().await?;
        let context_marker = self
            .newest(CONTEXT, |row| {
                let resumed = crate::context_rollover::resumes_native(&row.payload["update"]);
                let kind = text(row, "/update/sessionUpdate")?;
                Some(if resumed { PROMPT } else { kind }.to_owned())
            })
            .await?;
        let lifecycle = [Kind::Event("lifecycle")];
        let turn_control_evidence = last_event_at_ms.is_none()
            && (unknown
                || self
                    .newest(&lifecycle, |row| {
                        let idle = matches!(
                            text(row, "/status"),
                            Some("starting" | "running" | "exited" | "crashed")
                        );
                        (!idle).then_some(())
                    })
                    .await?
                    .is_some());
        let ends = [Kind::Event("turn_end"), Kind::Event("lifecycle")];
        let awaiting_provider_recovery = self
            .newest(&ends, |row| {
                let detail = text(row, "/detail");
                let crashed = text(row, "/status") == Some("crashed") && detail.is_some();
                (crashed || text(row, "/kind") == Some("turn_end")).then(|| {
                    detail.is_some_and(|text| text.contains(PROVIDER_AUTH_REQUIRED_PREFIX))
                })
            })
            .await?;
        Ok(RestoreHistory {
            event_count: bounds.count,
            next_seq,
            last_event_at_ms,
            context_marker,
            turn_control_evidence,
            awaiting_provider_recovery: awaiting_provider_recovery.unwrap_or(false),
            first_event_seq: bounds.first,
            last_event_seq: bounds.last,
        })
    }

    async fn hot_tail(&mut self, history: RestoreHistory) -> Result<RestoreTail> {
        let newest = Find {
            order: Order::Newest,
            limit: HOT_TAIL,
            bytes: HOT_TAIL_MAX_BYTES,
            // As the query of the old rows counts them, so the tail begins there.
            row_bytes: self.session_id.len() + 64,
            ..Find::default()
        };
        let rows = self.find(&newest).await?;
        let whole = history.event_count <= u64::try_from(rows.len())?;
        let rows = rows.into_iter().rev();
        let mut events: Vec<_> = rows.filter_map(|row| self.envelope(row)).collect();
        let trimmed = crate::persistence::bound_restored_hot_log(&mut events);
        Ok(RestoreTail {
            events,
            reached_start: whole && !trimmed,
            history: Some(history),
        })
    }
}

impl Store {
    /// The transcript of a session with a mark, `None` when it did not move.
    async fn moved_history(
        &self,
        id: &str,
    ) -> Result<Option<(Transcript<'static>, RestoreHistory)>> {
        let mut rows = self.transcript(id).await?;
        let Some(next_seq) = rows.moved_to() else {
            return Ok(None);
        };
        let history = rows.history_at_start(next_seq).await?;
        Ok(Some((rows, history)))
    }

    /// Take from the ledger what the index says about the moved sessions. One
    /// that cannot be read is named as such, and the others go on.
    pub(super) async fn index_moved_transcripts(
        &self,
        index: &mut [RestoreIndexRow],
    ) -> Result<()> {
        use futures::StreamExt as _;
        let marks = self.transcript_marks().await?;
        let marked: std::collections::HashSet<_> = marks.into_iter().map(|(id, _)| id).collect();
        let moved = index.iter_mut().filter(|row| marked.contains(&row.meta.id));
        futures::stream::iter(moved)
            .for_each_concurrent(4, |row| async move {
                match self.moved_history(&row.meta.id).await {
                    Ok(None) => {}
                    Ok(Some((_, history))) => {
                        if history.next_seq < row.next_seq {
                            tracing::error!(session = %row.meta.id, ledger = history.next_seq, store = row.next_seq, "the ledger lacks rows that this session had");
                        }
                        let next_seq = history.next_seq.max(row.next_seq);
                        row.learn(RestoreHistory { next_seq, ..history });
                    }
                    Err(error) => {
                        let error = error.context(TranscriptUnavailable);
                        row.unavailable = Some(format!("{error:#}"));
                    }
                }
            })
            .await;
        Ok(())
    }

    /// The tail of a moved session, `None` for one that did not move.
    ///
    /// # Errors
    /// [`TranscriptUnavailable`] when a moved one cannot be read.
    pub(super) async fn moved_restore_tail(&self, id: &str) -> Result<Option<RestoreTail>> {
        if !self.transcript_marked(id).await? {
            return Ok(None);
        }
        let read = async {
            match self.moved_history(id).await? {
                Some((mut rows, history)) => rows.hot_tail(history).await.map(Some),
                None => Ok(None),
            }
        };
        read.await.context(TranscriptUnavailable)
    }
}
