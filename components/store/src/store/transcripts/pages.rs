//! The pages of a transcript that its readers scroll through.

use std::collections::HashSet;
use std::ops::Range;

use anyhow::Result;

use super::{Find, Kind, Order, Row, Transcript};
use crate::model::{Envelope, QuestionPageSummary, bound_history_page, question_summary_title};

const PROMPT: &str = "user_message_chunk";

/// One question: the sequence of its first row, and its text.
pub(super) struct Question {
    pub(super) root: u64,
    text: String,
    /// It joined a turn that ran.
    pub(super) joined: bool,
}

/// Up to `limit` of the questions before `before`, oldest first, with the cursor
/// of the next page and the number of all questions.
pub(super) fn summaries(
    questions: &[Question],
    before: Option<u64>,
    limit: usize,
) -> Result<(Vec<QuestionPageSummary>, Option<u64>, u64)> {
    let shown = questions.partition_point(|one| before.is_none_or(|before| one.root < before));
    let first = shown.saturating_sub(limit);
    let mut pages = Vec::with_capacity(shown - first);
    for (at, question) in questions.iter().enumerate().take(shown).skip(first) {
        let ordinal = u64::try_from(at)? + 1;
        pages.push(QuestionPageSummary {
            id: question.root,
            title: question_summary_title(&question.text, ordinal),
            ordinal,
        });
    }
    let next = pages.first().filter(|_| first > 0).map(|page| page.id);
    // An empty page has always reported no total.
    let total = if pages.is_empty() { 0 } else { questions.len() };
    Ok((pages, next, u64::try_from(total)?))
}

/// The text of a prompt that a person asked, `None` for any other prompt.
fn asked(row: &Row) -> Option<&str> {
    let update = row.payload.get("update")?;
    let text = update.pointer("/content/text");
    let text = text.and_then(serde_json::Value::as_str).unwrap_or_default();
    let resumed = update.get("autoResumed");
    let resumed = resumed.and_then(serde_json::Value::as_bool);
    let actor = update.pointer("/promptOrigin/actor");
    let actor = actor.and_then(serde_json::Value::as_str).unwrap_or("human");
    (resumed != Some(true)
        && actor == "human"
        && !text.to_ascii_lowercase().contains("<system-reminder")
        && !matches!(text.trim_matches(' '), "/compact" | "/compress"))
    .then_some(text)
}

impl Transcript<'_> {
    /// A row as clients get it. One that this release cannot read is left out.
    pub(in crate::store) fn envelope(&self, row: Row) -> Option<Envelope> {
        let mut payload = row.payload;
        let cmid = crate::persistence::take_persisted_cmid(&mut payload);
        match serde_json::from_value(payload) {
            Ok(event) => Some(Envelope {
                session_id: self.session_id.clone(),
                seq: row.seq,
                event,
                cmid,
            }),
            Err(error) => {
                tracing::warn!(
                    %error,
                    session = %self.session_id,
                    seq = row.seq,
                    "skipping undecodable transcript event",
                );
                None
            }
        }
    }

    async fn envelopes(&mut self, range: Range<u64>) -> Result<Vec<Envelope>> {
        let rows = self
            .find(&Find {
                range,
                ..Find::default()
            })
            .await?;
        let rows = rows.into_iter();
        Ok(rows.filter_map(|row| self.envelope(row)).collect())
    }

    /// The questions of the rows in `range`, oldest first. A prompt of several
    /// rows is one question.
    pub(super) async fn questions(&mut self, range: Range<u64>) -> Result<Vec<Question>> {
        let whole = Find {
            range: range.clone(),
            ..Find::default()
        };
        let mut roots = HashSet::new();
        let mut in_prompt = false;
        for row in self.outline(&whole).await? {
            let prompt = row.update.as_deref() == Some(PROMPT);
            if prompt && !in_prompt {
                roots.insert(row.seq);
            }
            in_prompt = prompt;
        }
        let prompts = Find {
            range,
            kinds: &[Kind::Update(PROMPT)],
            ..Find::default()
        };
        let prompts = self.find(&prompts).await?.into_iter();
        let questions = prompts.filter(|row| roots.contains(&row.seq));
        Ok(questions
            .filter_map(|row| {
                Some(Question {
                    root: row.seq,
                    text: asked(&row)?.to_owned(),
                    joined: crate::store::managed_calls::joined_a_turn(&row.payload["update"]),
                })
            })
            .collect())
    }

    /// The rows from a question to the end of its turn, or to `before`.
    async fn question_page(&mut self, root: u64, before: u64) -> Result<Vec<Envelope>> {
        let end = Find {
            range: root..before,
            kinds: &[Kind::Event("turn_end")],
            limit: 1,
            ..Find::default()
        };
        let end = self.outline(&end).await?;
        let end = end.first().map_or(before, |row| row.seq + 1);
        self.envelopes(root..end).await
    }

    /// The page before `before`, oldest first, with the cursor of the next one
    /// and whether the transcript starts here.
    pub async fn history_page(
        &mut self,
        before: u64,
        limit: usize,
    ) -> Result<(Vec<Envelope>, Option<u64>, bool)> {
        let page = Find {
            range: 0..before,
            order: Order::Newest,
            limit,
            ..Find::default()
        };
        let rows = self.find(&page).await?.into_iter().rev();
        let events = bound_history_page(rows.filter_map(|row| self.envelope(row)).collect());
        let Some(oldest) = events.first().map(|event| event.seq) else {
            return Ok((events, None, true));
        };
        let earlier = Find {
            range: 0..oldest,
            limit: 1,
            ..Find::default()
        };
        let start = self.outline(&earlier).await?.is_empty();
        Ok((events, (!start).then_some(oldest), start))
    }

    /// The whole page of the last question before `before`.
    pub async fn question_page_before(
        &mut self,
        before: u64,
    ) -> Result<(Vec<Envelope>, Option<u64>, bool)> {
        let questions = self.questions(0..before).await?;
        let Some(question) = questions.last() else {
            return Ok((Vec::new(), None, true));
        };
        let events = self.question_page(question.root, before).await?;
        let start = questions.len() == 1;
        Ok((events, (!start).then_some(question.root), start))
    }

    /// Up to `limit` questions before `before`, oldest first, with the cursor of
    /// the next page and the number of all questions.
    pub async fn question_page_summaries(
        &mut self,
        before: Option<u64>,
        limit: usize,
    ) -> Result<(Vec<QuestionPageSummary>, Option<u64>, u64)> {
        let questions = self.questions(0..u64::MAX).await?;
        summaries(&questions, before, limit)
    }

    /// The page of the question that starts at `root`.
    pub async fn question_page_at(&mut self, root: u64) -> Result<Option<Vec<Envelope>>> {
        let questions = self.questions(0..u64::MAX).await?;
        let Ok(at) = questions.binary_search_by_key(&root, |question| question.root) else {
            return Ok(None);
        };
        let before = questions.get(at + 1).map_or(u64::MAX, |next| next.root);
        self.question_page(root, before).await.map(Some)
    }
}
