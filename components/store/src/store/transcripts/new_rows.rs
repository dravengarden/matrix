//! What the main Store does not know yet about a moved session.
//!
//! The ledger commits the rows alone. Their effects in the main Store follow:
//! notifications, cache facts, states of notices. `sessions.next_seq` is the
//! position of that: all effects of the events below it are here. It moves last,
//! in the commit that writes the notifications, so a crash in between repeats
//! the step, and every effect has to recognize a repeat.
//!
//! A position that is missing, or beyond the end of the ledger, is an error. To
//! begin at zero would tell the owner about the whole history again.

use anyhow::{Context as _, Result, bail, ensure};

use super::{Find, Kind, Snapshot, StorageBackend, Store, Stored, Transcript};
use super::{bound, content, decoded, sql};
use crate::file_origin::DataFile;
use crate::model::Envelope;
use crate::store::TranscriptUnavailable;
use crate::task_notifications::Occurrence;
use crate::transcript_anchors::SUBAGENT_UPDATE;

/// The last restore of the main Store that a session has dealt with, a private
/// key beside its mark.
fn restore_key(session_id: &str) -> String {
    format!("transcript_ledger:restore:{session_id}")
}

/// A stored row, and when it was written.
#[derive(Debug, Clone)]
pub struct NewRow {
    pub at_ms: i64,
    pub envelope: Envelope,
}

/// The rows that mean something to the main Store, of the events in
/// `from..to`.
#[derive(Debug, Default)]
pub struct NewRows {
    pub from: u64,
    pub to: u64,
    /// Turn ends, permission requests and lifecycle rows.
    pub rows: Vec<NewRow>,
    /// The rows of subagents that ended there. An end changes the row in place,
    /// so the row itself can be older than `from`; `terminalSeq` names the event.
    pub ended: Vec<NewRow>,
    /// Sequences of prompts.
    pub prompts: Vec<u64>,
}

const TELLING: &[Kind] = &[
    Kind::Event("turn_end"),
    Kind::Event("permission_request"),
    Kind::Event("lifecycle"),
];
const PROMPTS: &[Kind] = &[Kind::Update("user_message_chunk")];

impl Transcript<'_> {
    fn new_row(&self, row: super::Row) -> Option<NewRow> {
        let at_ms = row.at_ms;
        self.envelope(row)
            .map(|envelope| NewRow { at_ms, envelope })
    }

    /// Only in the ledger.
    async fn subagents_ended(&mut self, from: u64) -> Result<Vec<NewRow>> {
        let query = format!(
            "SELECT seq, updated_at_ms, payload, object FROM {} \
             WHERE session_id = $1 AND event_kind = 'update' AND update_kind = '{SUBAGENT_UPDATE}' \
             AND seq >= $2 AND (payload IS NULL OR \
             json_extract(payload, '$.update.terminalSeq') >= $3) ORDER BY seq",
            self.dialect.rows
        );
        let first = self.visible.start;
        let stored: Vec<Stored> = on!(&mut self.snapshot, tx => {
            sql::query_as(&query)
                .bind(&self.session_id)
                .bind(first)
                .bind(bound(from))
                .fetch_all(&mut *tx)
                .await
                .context("read the subagents that ended")?
        });
        let mut ended = Vec::new();
        for row in stored {
            let row = decoded(content(self.objects.as_ref(), row).await?)?;
            let at = row.payload.pointer("/update/terminalSeq");
            if at.and_then(serde_json::Value::as_u64) >= Some(from) {
                ended.extend(self.new_row(row));
            }
        }
        Ok(ended)
    }
}

impl Store {
    /// The rows of a moved session that the main Store has not applied yet.
    /// `None` when there is no new event.
    ///
    /// # Errors
    /// When the session has not moved, the ledger cannot be read, or the two
    /// databases do not fit together.
    pub async fn new_rows(&self, session_id: &str) -> Result<Option<NewRows>> {
        let from = self.applied_through(session_id).await?;
        let mut rows = self.transcript(session_id).await?;
        let to = rows.moved_to().context("the session has not moved")?;
        ensure!(
            from <= to,
            "the ledger ends at {to}, but the main Store has applied the events before {from}"
        );
        if from == to {
            return Ok(None);
        }
        let find = |kinds| Find {
            range: from..to,
            kinds,
            ..Find::default()
        };
        let telling = rows.find(&find(TELLING)).await?;
        let prompts = rows.outline(&find(PROMPTS)).await?;
        Ok(Some(NewRows {
            from,
            to,
            ended: rows.subagents_ended(from).await?,
            rows: telling
                .into_iter()
                .filter_map(|row| rows.new_row(row))
                .collect(),
            prompts: prompts.into_iter().map(|row| row.seq).collect(),
        }))
    }

    async fn applied_through(&self, session_id: &str) -> Result<u64> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("the ledger takes transcripts only from SQLite");
        };
        let next: Option<Option<i64>> =
            sql::query_scalar("SELECT next_seq FROM sessions WHERE id = $1")
                .bind(session_id)
                .fetch_optional(&db.pool)
                .await
                .context("read the position of a moved session")?;
        let next = next.flatten().context("the session has no position")?;
        u64::try_from(next).context("the session has a negative position")
    }

    /// Whether the main Store was restored since the session was last brought
    /// up to date at a start. The owner may have heard of its new rows then.
    pub async fn restored_behind_ledger(&self, session_id: &str) -> Result<bool> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("the ledger takes transcripts only from SQLite");
        };
        let dealt: Option<String> = sql::query_scalar("SELECT value FROM settings WHERE key = $1")
            .bind(restore_key(session_id))
            .fetch_optional(&db.pool)
            .await
            .context("read the restore a session has dealt with")?;
        let dealt = dealt.map(|epoch| epoch.parse()).transpose()?;
        Ok(self.origins.restored_since(DataFile::Main, dealt))
    }

    /// The session is up to date at a start without any new row.
    pub async fn settle_restore(&self, session_id: &str) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("the ledger takes transcripts only from SQLite");
        };
        let mut tx = sql::immediate(&db.pool, "settings::settle_restore").await?;
        self.note_restore(&mut tx, session_id).await?;
        sql::commit(tx).await.context("note the restore")
    }

    async fn note_restore(
        &self,
        tx: &mut sqlx::Transaction<'static, sqlx::Sqlite>,
        session_id: &str,
    ) -> Result<()> {
        // Without an observation the next start is as uncertain as this one.
        if let Some(Some(epoch)) = self.origins.last_restore(DataFile::Main) {
            sql::query(
                "INSERT INTO settings(key, value, updated_at_ms) VALUES ($1, $2, $3) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, \
                 updated_at_ms = excluded.updated_at_ms",
            )
            .bind(restore_key(session_id))
            .bind(epoch.to_string())
            .bind(chrono::Utc::now().timestamp_millis())
            .execute(&mut **tx)
            .await
            .context("note the restore a session has dealt with")?;
        }
        Ok(())
    }

    /// The last step for these rows: record the notifications, each with the time
    /// of its event, and move the position, in one commit. An occurrence whose
    /// time is over is left out, and one that is recorded stays as it is.
    /// `at_start` also settles [`Self::restored_behind_ledger`].
    pub async fn settle_new_rows(
        &self,
        session_id: &str,
        rows: &NewRows,
        occurrences: &[(Occurrence, i64)],
        now_ms: i64,
        at_start: bool,
    ) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("the ledger takes transcripts only from SQLite");
        };
        let (from, to) = (i64::try_from(rows.from)?, i64::try_from(rows.to)?);
        let mut tx = sql::immediate(&db.pool, "sessions::settle_new_rows")
            .await
            .context("begin the effects of new rows")?;
        for (occurrence, at_ms) in occurrences {
            let category = occurrence.category;
            let expires = at_ms.saturating_add(category.ttl_ms());
            if expires <= now_ms {
                continue;
            }
            sql::query(crate::store::task_notifications::INSERT_INTENT)
                .bind(&occurrence.dedupe_key)
                .bind(category.code())
                .bind(&occurrence.destination)
                .bind(&occurrence.marker)
                .bind(at_ms.saturating_add(category.delay_ms()))
                .bind(expires)
                .bind(at_ms)
                .bind(session_id)
                .execute(&mut *tx)
                .await
                .context("record a notification of a new row")?;
        }
        let moved = sql::query(
            "UPDATE sessions SET next_seq = $1, updated_at_ms = $2 \
             WHERE id = $3 AND next_seq IN ($4, $1)",
        )
        .bind(to)
        .bind(now_ms)
        .bind(session_id)
        .bind(from)
        .execute(&mut *tx)
        .await
        .context("move the position of a moved session")?;
        ensure!(
            moved.rows_affected() == 1,
            "the position of {session_id} moved meanwhile"
        );
        if at_start {
            self.note_restore(&mut tx, session_id).await?;
        }
        sql::commit(tx).await.context("commit the new rows")?;
        let ends: Vec<_> = rows.rows.iter().map(|row| row.envelope.clone()).collect();
        crate::store::eval_sources::mark_session_dirty(self, &ends);
        Ok(())
    }

    /// Which of these native conversations are being deleted at their provider
    /// for the active agent of the session. No row may name them any more.
    pub async fn purging_children(
        &self,
        session_id: &str,
        children: &[String],
    ) -> Result<Vec<String>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a session in SQLite can move");
        };
        let mut purging = Vec::new();
        for child in children {
            let found: bool = sql::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM native_conversation_purges p \
                 JOIN session_agents a ON a.provider = p.provider_id \
                 AND a.provider_account_id = p.account_id \
                 JOIN sessions s ON s.id = a.session_id AND s.machine_id = p.machine_id \
                 WHERE s.id = $1 AND a.state = 'active' AND p.state = 'purging' \
                 AND p.native_conversation_id = $2)",
            )
            .bind(session_id)
            .bind(child)
            .fetch_one(&db.pool)
            .await
            .context("read the conversations being deleted")?;
            if found {
                purging.push(child.clone());
            }
        }
        Ok(purging)
    }

    /// The last event of each worker that the ledger has for a moved session.
    /// Fails with [`TranscriptUnavailable`] when it cannot tell.
    pub async fn worker_positions(&self, session_id: &str) -> Result<Vec<(String, u64)>> {
        let read = async {
            let home = self.transcripts.0.get();
            let home = home.context("the ledger is not located")?;
            let rows: Vec<(String, i64)> = sql::query_as(
                "SELECT worker_epoch, durable_seq FROM core_transcript_positions \
                 WHERE session_id = $1",
            )
            .bind(session_id)
            .fetch_all(&home.pool)
            .await?;
            let rows = rows.into_iter();
            rows.map(|(epoch, seq)| Ok((epoch, u64::try_from(seq)?)))
                .collect::<Result<Vec<_>>>()
        };
        read.await.context(TranscriptUnavailable)
    }

    /// What the move of transcripts changes at the number of rows in `events`:
    /// the old rows of moved sessions do not count, and those of the ledger do.
    /// Both are counted in indexes. Nothing changes while the ledger cannot say.
    pub(in crate::store) async fn moved_row_difference(&self) -> Result<i64> {
        let marks = self.transcript_marks().await?;
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(0);
        };
        // Until a move is decided, the old rows are the session's.
        let moved = marks
            .into_iter()
            .filter(|(_, value)| value != super::MOVING);
        let moved: Vec<String> = moved.map(|(id, _)| id).collect();
        if moved.is_empty() {
            return Ok(0);
        }
        let kept = async {
            let home = self.transcripts.0.get().context("no ledger")?;
            let rows = sql::query_scalar::<_, i64>(
                "SELECT count(*) FROM core_transcript_rows WHERE session_id IN ( \
                     SELECT session_id FROM core_transcript_sessions WHERE NOT importing)",
            );
            anyhow::Ok(rows.fetch_one(&home.pool).await?)
        };
        let kept = match kept.await {
            Ok(kept) => kept,
            Err(error) => {
                let error = format!("{error:#}");
                tracing::warn!(%error, "the transcript rows in the ledger are not counted");
                return Ok(0);
            }
        };
        let old: i64 = sql::query_scalar(
            "SELECT count(*) FROM events WHERE session_id IN (SELECT value FROM json_each(?1))",
        )
        .bind(serde_json::to_string(&moved)?)
        .fetch_one(&db.pool)
        .await
        .context("count the old rows of moved transcripts")?;
        Ok(kept - old)
    }

    /// The sessions of this Store that have moved, for the catch-up at start.
    pub async fn moved_sessions(&self) -> Result<Vec<String>> {
        let marks = self.transcript_marks().await?;
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(Vec::new());
        };
        if marks.is_empty() {
            return Ok(Vec::new());
        }
        let here: Vec<String> =
            sql::query_scalar("SELECT id FROM sessions WHERE deleted_at_ms IS NULL")
                .fetch_all(&db.pool)
                .await
                .context("list the sessions")?;
        let here: std::collections::HashSet<_> = here.into_iter().collect();
        let moved = marks.into_iter().filter(|(_, value)| value == super::MOVED);
        let moved = moved.map(|(id, _)| id);
        Ok(moved.filter(|id| here.contains(id)).collect())
    }
}
