//! What a fork shows of its parents, and where a context or a fork begins, for
//! sessions whose rows the ledger keeps. The queries for the main Store are in
//! `session_lineage` and `context_start`; both must give the same answers.

use anyhow::Result;

use super::{As, Find, Kind, Order, Read, Row, Transcript};
use crate::context_rollover::{BOUNDARY_UPDATES, CLEAR_UPDATE};
use crate::model::{Envelope, QuestionPageSummary, bound_history_page};
use crate::store::Store;
use crate::store::managed_calls::joined_a_turn;
use crate::store::session_lineage::{
    LineageEdge, LineageHistoryPage, LineageQuestionPageDetail, MAX_QUESTION_PAGE_ROWS,
    decode_question_page_asc,
};

const PROMPT: Kind = Kind::Update("user_message_chunk");
const ANSWER: Kind = Kind::Update("agent_message_chunk");
/// A search reads about this much content at once.
const STEP_BYTES: usize = 4 * 1024 * 1024;

fn message_id(row: &Row) -> Option<&str> {
    row.payload.pointer("/update/messageId")?.as_str()
}

fn boundaries() -> Vec<Kind> {
    BOUNDARY_UPDATES
        .iter()
        .map(|kind| Kind::Update(kind))
        .collect()
}

impl Transcript<'_> {
    /// The first row, in the order of `find`, for which `look` has an answer.
    async fn search<T>(
        &mut self,
        mut find: Find<'_>,
        mut look: impl FnMut(&Row) -> Option<T>,
    ) -> Result<Option<T>> {
        find.bytes = STEP_BYTES;
        loop {
            let step = self.find(&find).await?;
            if let Some(found) = step.iter().find_map(&mut look) {
                return Ok(Some(found));
            }
            let Some(last) = step.last() else {
                return Ok(None);
            };
            match find.order {
                Order::Oldest => find.range.start = last.seq + 1,
                Order::Newest => find.range.end = last.seq,
            }
        }
    }

    /// One page of what `edge` shows. A row that this release cannot read is
    /// left out.
    pub(in crate::store) async fn lineage_page(
        &mut self,
        edge: &LineageEdge,
        before_seq: u64,
        page_size: usize,
    ) -> Result<LineageHistoryPage> {
        let page = Find {
            range: 0..before_seq.min(edge.before_seq),
            order: Order::Newest,
            limit: page_size,
            ..Find::default()
        };
        let mut events = Vec::new();
        for row in self.read(&page).await?.into_iter().rev() {
            match row {
                Read::Row(row) => events.extend(self.envelope(row)),
                Read::Undecodable { seq, error, .. } => {
                    tracing::warn!(%error, seq, "skipping malformed lineage event JSON");
                }
            }
        }
        let events = bound_history_page(events);
        let oldest = events.first().map(|event| event.seq);
        let earlier = match oldest {
            Some(oldest) => self.bounds(0..oldest).await?.count > 0,
            None => false,
        };
        Ok(LineageHistoryPage {
            events,
            next_before_seq: oldest.filter(|_| earlier),
            reached_start: !earlier,
            // The ledger holds the rows for the fork in the commit that has all
            // of them.
            is_sealed: self.moved_to().is_some_and(|end| end >= edge.before_seq),
            segment_id: None,
            edge_version: edge.edge_version,
        })
    }

    pub(in crate::store) async fn lineage_question_pages(
        &mut self,
        edge: &LineageEdge,
        before: Option<u64>,
        limit: usize,
    ) -> Result<(Vec<QuestionPageSummary>, Option<u64>, u64)> {
        let questions = self.lineage_questions(edge).await?;
        super::pages::summaries(&questions, before, limit.clamp(1, 200))
    }

    async fn lineage_questions(
        &mut self,
        edge: &LineageEdge,
    ) -> Result<Vec<super::pages::Question>> {
        let mut questions = self.questions(0..edge.before_seq).await?;
        questions.retain(|question| !question.joined);
        Ok(questions)
    }

    pub(in crate::store) async fn lineage_question_page(
        &mut self,
        edge: &LineageEdge,
        root: u64,
        after_seq: Option<u64>,
    ) -> Result<Option<LineageQuestionPageDetail>> {
        let questions = self.lineage_questions(edge).await?;
        let Ok(at) = questions.binary_search_by_key(&root, |question| question.root) else {
            return Ok(None);
        };
        let next = questions.get(at + 1).map(|next| next.root);
        let before = next.unwrap_or(edge.before_seq);
        let end = Find {
            range: root..before,
            kinds: &[Kind::Event("turn_end")],
            limit: 1,
            ..Find::default()
        };
        let end = self.outline(&end).await?;
        let end = end.first().map_or(before, |row| row.seq + 1);
        let from = after_seq.map_or(root, |after| after.max(root));
        let shown = usize::try_from(MAX_QUESTION_PAGE_ROWS)?;
        let rows = Find {
            range: from..end,
            limit: shown + 1,
            ..Find::default()
        };
        let mut rows = self.read(&rows).await?;
        let more = rows.len() > shown;
        rows.truncate(shown);
        let rows = rows.into_iter().filter_map(|row| match row {
            Read::Row(row) => Some((i64::try_from(row.seq).ok()?, row.payload)),
            Read::Undecodable { .. } => None,
        });
        Ok(Some(decode_question_page_asc(
            &edge.parent_session_id,
            rows.collect(),
            more,
            from == root,
        )))
    }

    /// The update of the newest Clear, renewal or switch of the agent.
    pub(in crate::store) async fn context_boundary(&mut self) -> Result<Option<Row>> {
        let newest = Find {
            kinds: &boundaries(),
            order: Order::Newest,
            limit: 1,
            ..Find::default()
        };
        Ok(self.find(&newest).await?.pop())
    }

    /// The first prompts of the context that is current at `before`.
    pub(in crate::store) async fn context_opening(
        &mut self,
        before: u64,
        limit: usize,
    ) -> Result<Vec<Envelope>> {
        let boundary = Find {
            range: 0..before,
            kinds: &boundaries(),
            order: Order::Newest,
            limit: 1,
            ..Find::default()
        };
        let boundary = self.outline(&boundary).await?;
        let prompts = Find {
            range: boundary.first().map_or(0, |row| row.seq + 1)..before,
            kinds: &[PROMPT],
            limit,
            ..Find::default()
        };
        let rows = self.find(&prompts).await?.into_iter();
        Ok(rows.filter_map(|row| self.envelope(row)).collect())
    }

    pub(in crate::store) async fn latest_clear(&mut self) -> Result<Option<u64>> {
        let newest = Find {
            kinds: &[Kind::Update(CLEAR_UPDATE)],
            order: Order::Newest,
            limit: 1,
            ..Find::default()
        };
        Ok(self.outline(&newest).await?.first().map(|row| row.seq))
    }

    /// Where the turn ends that the message `id` finished, if it did. `busy`
    /// says whether the last turn may still run.
    pub(in crate::store) async fn turn_after_message(
        &mut self,
        id: &str,
        busy: bool,
    ) -> Result<Option<u64>> {
        let floor = self.context_boundary().await?;
        let floor = floor.map_or(0, |row| row.seq + 1);
        let answers = Find {
            range: floor..u64::MAX,
            kinds: &[ANSWER],
            order: Order::Newest,
            ..Find::default()
        };
        let message = self.search(answers, |row| {
            (message_id(row) == Some(id)).then_some(row.seq)
        });
        let Some(message) = message.await? else {
            return Ok(None);
        };
        let turn_end = Kind::Event("turn_end");
        let after = Find {
            range: message + 1..u64::MAX,
            kinds: &[turn_end, PROMPT],
            ..Find::default()
        };
        let boundary = self.search(after, |row| {
            let end = row.payload["kind"] == "turn_end";
            (end || !joined_a_turn(&row.payload["update"])).then_some((row.seq, end))
        });
        let boundary = boundary.await?;
        let later = Find {
            range: message + 1..boundary.map_or(u64::MAX, |(seq, _)| seq),
            kinds: &[ANSWER],
            ..Find::default()
        };
        let later = self.search(later, |row| {
            message_id(row).filter(|other| *other != id).map(|_| ())
        });
        if later.await?.is_some() {
            return Ok(None);
        }
        Ok(match boundary {
            Some((seq, end)) => Some(seq + u64::from(end)),
            None if busy => None,
            None => self.moved_to(),
        })
    }
}

impl Store {
    /// The session's transcript, when the ledger keeps it.
    pub(in crate::store) async fn ledger_transcript(
        &self,
        session_id: &str,
    ) -> Result<Option<Transcript<'static>>> {
        self.if_in_ledger(session_id, As::Session).await
    }

    /// The parent's rows for the fork of `edge`, when the ledger keeps them.
    /// Those of an archived segment are in the main Store.
    pub(in crate::store) async fn ledger_lineage(
        &self,
        edge: &LineageEdge,
    ) -> Result<Option<Transcript<'static>>> {
        if edge.segment_id.is_some() || edge.before_seq == 0 {
            return Ok(None);
        }
        let fork = As::Fork(&edge.child_session_id);
        self.if_in_ledger(&edge.parent_session_id, fork).await
    }

    /// Whether the parent's rows are still there for the fork of `edge`.
    pub async fn lineage_is_readable(&self, edge: &LineageEdge) -> Result<bool> {
        match self.ledger_lineage(edge).await? {
            Some(mut rows) => Ok(rows.bounds(0..edge.before_seq).await?.count > 0),
            None => {
                self.session_has_live_events_before(&edge.parent_session_id, edge.before_seq)
                    .await
            }
        }
    }
}
