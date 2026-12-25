//! Rows for sessions that have moved. Such a session has granted a lease before
//! a call is recorded, and it queues and delivers its notices itself. The rows
//! here wait for its answer; its old row in the main Store is never asked.

use anyhow::ensure;

use super::super::{Leased, Record, Request, State, matches_request};
use super::projection::{Kinds, notice_tables};
use super::{NoticeDeliveryState, Result, notice_kind_or_call, notice_table};
use crate::store::notices::{
    ledger::{NoticeTables, moves},
    reads as rows,
};
use crate::store::{StorageBackend, Store, observed_sql as sql};

macro_rules! on_pool {
    ($store:expr, $db:ident => $body:expr) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

/// Why a notice of a moved session is `unknown` when the turn that could have
/// used it is over and its transcript, read to the end, shows no echo.
pub const ECHO_UNREADABLE: &str = "echo_unreadable";

pub mod handing_over;
#[cfg(test)]
mod tests;

impl Store {
    pub(in crate::store::managed_calls) fn check_call_admission(
        record: &Record,
        request: &Request,
    ) -> Result<()> {
        ensure!(
            record.validate()
                && record.state == State::Queued
                && record.revision == 1
                && matches_request(record, request),
            "invalid managed call admission"
        );
        Ok(())
    }

    /// [`Self::admit_managed_call_in_turn`] for sessions that have granted a lease.
    pub async fn admit_leased_managed_call(
        &self,
        record: &Record,
        request: &Request,
        owner_turn: Option<i64>,
        leased: Leased<'_>,
    ) -> Result<Record> {
        Self::check_call_admission(record, request)?;
        on_pool!(self, db => db.admit_managed_call(record, request, owner_turn, leased).await)
    }

    /// A call that this session is an end of. For its lease, so the call is still in
    /// the main Store.
    pub async fn managed_call_of(&self, session: &str, call: &str) -> Result<Option<Record>> {
        on_pool!(self, db => db.managed_call_of(session, call).await)
    }

    /// The notices of a moved session that neither its answer nor its transcript
    /// has settled, oldest first.
    pub async fn waiting_notices(&self, session: &str) -> Result<Vec<String>> {
        // The actors ask about their own.
        let kinds = if self.notices_tell_themselves().await? {
            Kinds::Rest
        } else {
            Kinds::All
        };
        let each = notice_tables(kinds)
            .map(|(table, ..)| {
                format!(
                    "SELECT completion_id, created_at_ms FROM {table} \
                     WHERE parent_session_id = $1 AND state = 'enqueued'"
                )
            })
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        let all = format!(
            "SELECT completion_id FROM ({each}) AS waiting ORDER BY created_at_ms, completion_id"
        );
        let ids: Vec<String> =
            on_pool!(self, db => sql::query_scalar(&all).bind(session).fetch_all(&db.pool).await?);
        Ok(ids)
    }

    /// Whether this notice of this session ended because nobody could read its
    /// echo. Only such a notice can be closed by a person.
    pub async fn notice_echo_unreadable(&self, session: &str, completion_id: &str) -> Result<bool> {
        if moves(notice_kind_or_call(completion_id)) {
            let stay = self.stay::<NoticeTables>().await?;
            if let Some(home) = stay.home() {
                let of = (session.to_owned(), completion_id.to_owned());
                let read = move |db: &_| rows::ended_as(db, &of.0, &of.1, ECHO_UNREADABLE);
                return home.read::<NoticeTables, _>(read).await;
            }
        }
        let select = format!(
            "SELECT EXISTS(SELECT 1 FROM {} WHERE parent_session_id = $1 \
             AND completion_id = $2 AND state = 'unknown' AND reason = $3)",
            notice_table(completion_id)
        );
        let found: bool = on_pool!(self, db => sql::query_scalar(&select)
            .bind(session)
            .bind(completion_id)
            .bind(ECHO_UNREADABLE)
            .fetch_one(&db.pool)
            .await?);
        Ok(found)
    }

    /// The turn that could have used this notice is over. Settle it by the rows of
    /// its session; if it still waits then, nobody could read its echo.
    ///
    /// Reads from the start: a notice ends here only after all rows were seen.
    ///
    /// # Errors
    /// When the transcript cannot be read. Then the notice stays as it is.
    pub async fn settle_after_turn(
        &self,
        session: &str,
        completion_id: &str,
        now_ms: i64,
    ) -> Result<()> {
        self.project_actor_notices(session, 0).await?;
        let unreadable = (NoticeDeliveryState::Unknown, ECHO_UNREADABLE);
        self.settle_told_notice(session, completion_id, unreadable, now_ms)
            .await?;
        Ok(())
    }

    /// End a notice as its session said. Only one without an echo: what the
    /// transcript shows counts more. One that another session gets ([`handing_over`])
    /// ends only as `consumed`, because nobody needs it then. Repeating it changes
    /// nothing.
    pub async fn settle_told_notice(
        &self,
        session: &str,
        completion_id: &str,
        (state, reason): (NoticeDeliveryState, &str),
        now_ms: i64,
    ) -> Result<bool> {
        let state = match state {
            NoticeDeliveryState::Consumed => "consumed",
            NoticeDeliveryState::Unknown => "unknown",
            NoticeDeliveryState::Enqueued
            | NoticeDeliveryState::Accepted
            | NoticeDeliveryState::PendingSync => {
                anyhow::bail!("a session's answer only ends a notice")
            }
        };
        ensure!(!reason.is_empty(), "a notice ends with a reason");
        let _here = self
            .change_notice_in_main(notice_kind_or_call(completion_id))
            .await?;
        let stays = if state == "consumed" {
            ""
        } else {
            " AND reason IS NULL"
        };
        let update = format!(
            "UPDATE {} SET state = $3, reason = $4, \
                 updated_at_ms = CASE WHEN updated_at_ms >= $5 THEN updated_at_ms + 1 ELSE $5 END \
             WHERE parent_session_id = $1 AND completion_id = $2 \
               AND state = 'enqueued' AND echo_seq IS NULL{stays}",
            notice_table(completion_id)
        );
        let changed = on_pool!(self, db => sql::query(&update)
            .bind(session)
            .bind(completion_id)
            .bind(state)
            .bind(reason)
            .bind(now_ms)
            .execute(&db.pool)
            .await?
            .rows_affected());
        Ok(changed == 1)
    }
}
