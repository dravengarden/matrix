//! A notice of a session that another one took over. First the row says who gets it,
//! then the session gives it back, and only then the other one gets it. So never do
//! two agents get it, and a crash loses nothing: whoever finds the row goes on.
//!
//! The row stays `enqueued` until the end. Its `reason` says the rest.
use serde::{Deserialize, Serialize};

use super::{
    Kinds, Result, StorageBackend, Store, moves, notice_kind_or_call, notice_table, notice_tables,
    sql,
};

const PREFIX: &str = "handing_over:";
/// As the Hub's way ends one.
const HANDED_OVER: &str = "handed_off";

/// Where a notice goes that its session has given back or is asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandingOver {
    pub to: String,
    /// The session may have dropped its own copy.
    pub text: String,
}

/// A notice on its way to another session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leaving {
    pub session: String,
    pub notice: String,
    pub over: HandingOver,
}

impl Store {
    /// Note who gets the notice, or that somebody else gets it now. False: it has an
    /// end or an echo, or is not in the main Store.
    ///
    /// Until [`Self::notice_stays`] or [`Self::notice_was_handed_over`], no answer of
    /// the session ends the row.
    pub async fn hand_notice_over(
        &self,
        session: &str,
        notice: &str,
        over: &HandingOver,
        now_ms: i64,
    ) -> Result<bool> {
        let kind = notice_kind_or_call(notice);
        if moves(kind) && self.notices_tell_themselves().await? {
            return Ok(false);
        }
        let reason = format!("{PREFIX}{}", serde_json::to_string(over)?);
        let unsent = "state = 'enqueued' AND echo_seq IS NULL \
                      AND (reason IS NULL OR SUBSTR(reason, 1, 13) = 'handing_over:')";
        let set = "reason = $3";
        self.change_leaving(session, notice, (set, unsent), Some(&reason), now_ms)
            .await
    }

    /// The agent has it, or may have it. It settles as every other one.
    pub async fn notice_stays(&self, session: &str, notice: &str, now_ms: i64) -> Result<()> {
        // The echo may be there already.
        let leaving = "SUBSTR(reason, 1, 13) = 'handing_over:'";
        let set = "reason = $3";
        self.change_leaving(session, notice, (set, leaving), None, now_ms)
            .await?;
        Ok(())
    }

    /// The other session has it.
    pub async fn notice_was_handed_over(
        &self,
        session: &str,
        notice: &str,
        now_ms: i64,
    ) -> Result<()> {
        let leaving = "state = 'enqueued' AND SUBSTR(reason, 1, 13) = 'handing_over:'";
        let set = "state = 'unknown', reason = $3";
        self.change_leaving(session, notice, (set, leaving), Some(HANDED_OVER), now_ms)
            .await?;
        Ok(())
    }

    async fn change_leaving(
        &self,
        session: &str,
        notice: &str,
        (set, only): (&str, &str),
        reason: Option<&str>,
        now_ms: i64,
    ) -> Result<bool> {
        let _here = self
            .change_notice_in_main(notice_kind_or_call(notice))
            .await?;
        let update = format!(
            "UPDATE {} SET {set}, \
                 updated_at_ms = CASE WHEN updated_at_ms >= $4 THEN updated_at_ms + 1 ELSE $4 END \
             WHERE parent_session_id = $1 AND completion_id = $2 AND {only}",
            notice_table(notice)
        );
        let changed = on_pool!(self, db => sql::query(&update)
            .bind(session)
            .bind(notice)
            .bind(reason)
            .bind(now_ms)
            .execute(&db.pool)
            .await?
            .rows_affected());
        Ok(changed == 1)
    }

    /// The notices that are on their way to another session, the oldest first.
    pub async fn leaving_notices(&self) -> Result<Vec<Leaving>> {
        let kinds = if self.notices_tell_themselves().await? {
            Kinds::Rest
        } else {
            Kinds::All
        };
        let each = notice_tables(kinds)
            .map(|(table, ..)| {
                format!(
                    "SELECT parent_session_id, completion_id, reason, created_at_ms FROM {table} \
                     WHERE state = 'enqueued' AND SUBSTR(reason, 1, 13) = 'handing_over:'"
                )
            })
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        let all = format!(
            "SELECT parent_session_id, completion_id, reason FROM ({each}) AS leaving \
             ORDER BY created_at_ms, completion_id"
        );
        let rows: Vec<(String, String, String)> =
            on_pool!(self, db => sql::query_as(&all).fetch_all(&db.pool).await?);
        let read = |(session, notice, reason): (String, String, String)| {
            let over = reason.strip_prefix(PREFIX).unwrap_or(&reason);
            let over = serde_json::from_str(over)?;
            Ok(Leaving {
                session,
                notice,
                over,
            })
        };
        rows.into_iter().map(read).collect()
    }
}
