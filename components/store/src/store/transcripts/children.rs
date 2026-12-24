//! Which child conversations moved sessions name, remembered for a batch of
//! native purges: each of them asks every moved session of its account, twice.

use std::collections::{HashMap, HashSet};

use anyhow::{Context as _, Result};

use super::super::Store;
use super::super::native_conversation_purges::children::children_named;
use super::super::observed_sql as sql;
use super::Home;
use crate::transcript_anchors::SUBAGENT_UPDATE;

/// Whatever can add a name to a transcript changes one of these: a new row, a
/// changed row about a subagent, a Clear, and another copy of the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct State {
    next_seq: i64,
    cleared_before: i64,
    subagent_rows: i64,
    changed_at_ms: i64,
}

#[derive(Default)]
pub(super) struct Named(tokio::sync::Mutex<HashMap<String, (State, HashSet<String>)>>);

impl Store {
    /// Read every moved session again for the next purge.
    pub async fn forget_named_children(&self) {
        if let Some(home) = self.transcripts.0.get() {
            home.named.0.lock().await.clear();
        }
    }

    /// Whether one of these moved sessions names the conversation. Only those that
    /// changed since they were read last are read again.
    ///
    /// # Errors
    /// When the ledger or one of the transcripts cannot be read. Nobody knows then.
    pub(in crate::store) async fn moved_sessions_name(
        &self,
        sessions: &[String],
        child: &str,
    ) -> Result<bool> {
        if sessions.is_empty() {
            return Ok(false);
        }
        let home = self.transcripts.0.get();
        let home = home.context("transcript_unavailable: the ledger is not located")?;
        let mut named = home.named.0.lock().await;
        // Before the rows: what changes in between is read again next time.
        let states = home.states(sessions).await?;
        for session in sessions {
            // One that the ledger does not have is an error below.
            let state = states.get(session);
            if let Some((read, children)) = named.get(session)
                && Some(read) == state
            {
                if children.contains(child) {
                    return Ok(true);
                }
                continue;
            }
            named.remove(session);
            let mut rows = self.transcript(session).await?;
            let children = children_named(&mut rows).await?;
            let found = children.contains(child);
            // With a pending Clear some rows are hidden that the state still counts.
            if let Some(state) = state
                && state.cleared_before == rows.visible.start
            {
                named.insert(session.clone(), (*state, children));
            }
            if found {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl Home {
    async fn states(&self, sessions: &[String]) -> Result<HashMap<String, State>> {
        let query = format!(
            "SELECT s.session_id, s.next_seq, s.cleared_before, \
                 count(r.seq), coalesce(max(r.updated_at_ms), 0) \
             FROM core_transcript_sessions s LEFT JOIN core_transcript_rows r \
                 ON r.session_id = s.session_id AND r.event_kind = 'update' \
                 AND r.update_kind = '{SUBAGENT_UPDATE}' \
             WHERE s.session_id IN (SELECT value FROM json_each($1)) \
                 AND NOT s.importing AND s.deleted_at_ms IS NULL \
             GROUP BY s.session_id"
        );
        let mut tx = sql::begin(&self.pool).await.context("open the ledger")?;
        let states: Vec<(String, i64, i64, i64, i64)> = sql::query_as(&query)
            .bind(serde_json::to_string(sessions)?)
            .fetch_all(&mut *tx)
            .await
            .context("ask what changed in the ledger")?;
        let states = states.into_iter();
        let state = |(id, next_seq, cleared_before, subagent_rows, changed_at_ms)| {
            let state = State {
                next_seq,
                cleared_before,
                subagent_rows,
                changed_at_ms,
            };
            (id, state)
        };
        Ok(states.map(state).collect())
    }
}
