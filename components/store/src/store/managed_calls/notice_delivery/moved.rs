//! The notices of a session whose transcript is in the ledger.
//!
//! The Hub's own batch stores its rows and settles the notices in one commit. A
//! moved transcript has no such commit: its rows are durable first, and the
//! notices follow. The rules are the same `project_events_sqlite`; only what it
//! asks `events` is read from the ledger, outside of its transaction.

use std::collections::HashMap;
use std::ops::Range;

use anyhow::{Result, ensure};

use super::echo::{self, TurnEnd};
use super::projection::{notice_tables, project_events_sqlite};
use crate::model::Envelope;
use crate::store::transcript_steps::{PROMPT, TURN_END, event};
use crate::store::transcripts::{Find, Kind, Outline, Read, Row, Transcript};
use crate::store::{StorageBackend, Store, observed_sql as sql};

const LIFECYCLE: Kind = Kind::Event("lifecycle");
const STEP_ROWS: usize = 256;
const STEP_BYTES: usize = 4 << 20;

/// The later event that asks whether the turn of a notice was over before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Asks {
    /// It may be one more block of the notice.
    UntaggedPrompt,
    /// It may end the turn of the notice.
    TurnEnd,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Question {
    cmid: String,
    /// The rows between the echo and the event.
    between: Range<u64>,
    asks: Asks,
}

/// What the ledger said. Rows do not change, so an answer stays true.
#[derive(Debug, Default)]
pub(in crate::store) struct Answers {
    known: HashMap<Question, bool>,
    open: Vec<Question>,
    /// Who queues the notices of this session.
    pub(super) queue: Queue,
}

/// Where the proof of a dispatch is.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Queue {
    /// In `prompt_dispatches`.
    #[default]
    Hub,
    /// In the origin that the Controller stamps on the echo. Only the session's
    /// actor arms an echo with the ID of a notice.
    Actor,
}

impl Answers {
    /// Whether the turn of the notice was over before the event at `seq`. A
    /// question without an answer yet makes the transaction void.
    pub(super) fn ended(&mut self, cmid: &str, echo: i64, seq: i64, asks: Asks) -> Result<bool> {
        let question = Question {
            cmid: cmid.to_owned(),
            between: u64::try_from(echo)?.saturating_add(1)..u64::try_from(seq)?,
            asks,
        };
        if let Some(ended) = self.known.get(&question) {
            return Ok(*ended);
        }
        self.open.push(question);
        Ok(false)
    }

    async fn read(&mut self, rows: &mut Transcript<'_>) -> Result<()> {
        for question in std::mem::take(&mut self.open) {
            let Question { cmid, between, .. } = &question;
            let ended = match question.asks {
                Asks::UntaggedPrompt => !echo::only_the_notice(rows, cmid, between.clone()).await?,
                Asks::TurnEnd => {
                    echo::turn_end(rows, cmid, between.clone()).await? != TurnEnd::Open
                }
            };
            self.known.insert(question, ended);
        }
        Ok(())
    }
}

enum Step {
    Event(Box<Envelope>),
    /// This release cannot decode the row.
    Undecodable {
        seq: u64,
        at_ms: i64,
    },
}

impl Step {
    fn of(session: &str, read: &Read) -> Self {
        let (seq, at_ms) = match read {
            Read::Row(Row { seq, at_ms, .. }) | Read::Undecodable { seq, at_ms, .. } => {
                (*seq, *at_ms)
            }
        };
        if let Read::Row(row) = read
            && let Some(event) = event(row)
        {
            return Self::Event(Box::new(Envelope {
                session_id: session.to_owned(),
                seq,
                event,
                cmid: row.text("/cmid").map(str::to_owned),
            }));
        }
        Self::Undecodable { seq, at_ms }
    }
}

/// The row may be the echo of a notice that was handed over before, or the end
/// of the turn of one that has arrived. Nobody can tell, so both are
/// unconfirmed. A later echo still settles the first.
async fn doubt(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session: &str,
    (seq, at_ms, label): (u64, i64, Option<&Outline>),
    now_ms: i64,
) -> Result<()> {
    let seq = i64::try_from(seq)?;
    let cmid = label.and_then(|label| label.cmid.as_deref());
    // The end of a turn or a worker is no echo, whatever else it says.
    let event = label.and_then(|label| label.event.as_deref());
    let echo = !matches!(event, Some("turn_end" | "lifecycle"));
    for (table, key, _) in notice_tables() {
        sql::query(&format!(
            "UPDATE {table} SET state = 'unknown', reason = 'turn_unconfirmed', \
                 updated_at_ms = MAX(updated_at_ms + 1, $3) \
             WHERE parent_session_id = $1 AND state = 'accepted' \
               AND echo_seq IS NOT NULL AND echo_seq < $2"
        ))
        .bind(session)
        .bind(seq)
        .bind(now_ms)
        .execute(&mut **tx)
        .await?;
        if !echo {
            continue;
        }
        // Without a margin for the clock: a later claim must not change when
        // the row is read again. A notice missed here stays claimed, and
        // recovery does not send it either.
        sql::query(&format!(
            "UPDATE {table} SET state = 'unknown', reason = 'dispatch_unconfirmed', \
                 updated_at_ms = MAX(updated_at_ms + 1, $4) \
             WHERE parent_session_id = $1 AND state = 'enqueued' AND ({key} = $2 \
               OR ($2 IS NULL AND dispatch_started_at_ms <= $3))"
        ))
        .bind(session)
        .bind(cmid)
        .bind(at_ms)
        .bind(now_ms)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

impl Store {
    /// Settle the notices of a moved session by its rows from `from` on, and
    /// return where to go on. The caller keeps that position and may lose it:
    /// rows that are read again change nothing. Sends nothing.
    ///
    /// A row that this release cannot decode does not stop the others. What it
    /// may have settled is unconfirmed, and never sent again.
    ///
    /// # Errors
    /// When the transcript cannot be read. Then the notices stay as they are.
    pub async fn project_moved_notices(&self, session: &str, from: u64) -> Result<u64> {
        self.follow_notices(session, from, Queue::Hub).await
    }

    /// [`Self::project_moved_notices`] for a session whose queue has moved too.
    ///
    /// # Errors
    /// When the transcript cannot be read. Then the notices stay as they are.
    pub async fn project_actor_notices(&self, session: &str, from: u64) -> Result<u64> {
        self.follow_notices(session, from, Queue::Actor).await
    }

    async fn follow_notices(&self, session: &str, from: u64, queue: Queue) -> Result<u64> {
        ensure!(
            self.transcript_moved(session).await?,
            "the rows of {session} settle its notices in their own commit"
        );
        let StorageBackend::Sqlite(db) = &self.backend else {
            unreachable!("only sessions of a SQLite Store move");
        };
        let mut rows = self.transcript(session).await?;
        let Some(last) = rows.bounds(from..u64::MAX).await?.last else {
            return Ok(from);
        };
        let end = last.saturating_add(1);
        let mut step = Find {
            range: from..end,
            kinds: &[PROMPT, TURN_END, LIFECYCLE, Kind::Unknown],
            limit: STEP_ROWS,
            bytes: STEP_BYTES,
            ..Find::default()
        };
        let mut undecodable = Vec::new();
        loop {
            let found = rows.read(&step).await?;
            let Some(last) = found.last().map(Read::seq) else {
                break;
            };
            step.range.start = last.saturating_add(1);
            let mut steps = Vec::new();
            for read in found {
                let read = Step::of(session, &read);
                let mut label = None;
                if let Step::Undecodable { seq, .. } = read {
                    undecodable.push(seq);
                    let one = Find {
                        range: seq..seq.saturating_add(1),
                        ..Find::default()
                    };
                    label = rows.outline(&one).await?.pop();
                }
                steps.push((read, label));
            }
            let mut answers = Answers {
                queue,
                ..Answers::default()
            };
            loop {
                let label = "notice_delivery::project_moved_notices";
                let mut tx = sql::labeled_begin(&db.pool, "BEGIN IMMEDIATE", label).await?;
                let now_ms = chrono::Utc::now().timestamp_millis();
                for (step, label) in &steps {
                    match step {
                        Step::Event(event) => {
                            let event = std::slice::from_ref(&**event);
                            project_events_sqlite(&mut tx, event, now_ms, Some(&mut answers))
                                .await?;
                        }
                        Step::Undecodable { seq, at_ms } => {
                            let row = (*seq, *at_ms, label.as_ref());
                            doubt(&mut tx, session, row, now_ms).await?;
                        }
                    }
                }
                if answers.open.is_empty() {
                    sql::commit(tx).await?;
                    break;
                }
                sql::rollback(tx).await?;
                answers.read(&mut rows).await?;
            }
        }
        if let Some(first) = undecodable.first() {
            tracing::warn!(
                session,
                first,
                count = undecodable.len(),
                "this release cannot decode rows of a transcript; notices they may settle are unconfirmed"
            );
        }
        Ok(end)
    }
}
