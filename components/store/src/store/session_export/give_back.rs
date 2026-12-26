//! The rows of a session that goes back from its actor to the Hub.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result, ensure};
use serde_json::Value;

use super::{Dispatch, Store, StoredSession, Transfer, read, sql};
use crate::model::QueuedMessage;
use crate::store::{session_agents::mirror_sqlite, session_fence};

/// What the main Store gets. Everything else in it is current: the Hub went on
/// writing it.
#[derive(Clone, Debug, Default)]
pub struct Back {
    pub queue: Vec<QueuedMessage>,
    pub drafts: Vec<QueuedMessage>,
    /// None: nobody changed it.
    pub title: Option<String>,
    pub config_preferences: Option<Value>,
    /// Those that differ, by prefix.
    pub settings: BTreeMap<&'static str, Value>,
    /// Prompts that the actor sent, oldest first. Their numbers are not used.
    pub dispatches: Vec<Dispatch>,
    /// Those that the main Store does not know.
    pub transfers: Vec<Transfer>,
    pub wakeup: Option<(i64, String)>,
    /// The message IDs of prompts of the actor whose text is in these rows or was shown.
    /// It is not written: only the records of these end after the hand over.
    pub settled: BTreeSet<String>,
}

impl Back {
    /// Whether the main Store has all of this.
    ///
    /// # Errors
    /// With the first part that differs, without its content.
    pub fn check(&self, stored: &StoredSession) -> Result<()> {
        let same = |rows: Option<Vec<QueuedMessage>>, wanted: &[QueuedMessage]| {
            let rows = rows.context("the rows cannot be read")?;
            anyhow::Ok(serde_json::to_value(rows)? == serde_json::to_value(wanted)?)
        };
        ensure!(same(stored.queue(), &self.queue)?, "the queue differs");
        ensure!(same(stored.drafts(), &self.drafts)?, "the drafts differ");
        let column = |name: &str| stored.columns.get(name).and_then(Value::as_str);
        let title = self.title.as_deref();
        ensure!(
            title.is_none() || title == column("title"),
            "the title differs"
        );
        if let Some(wanted) = &self.config_preferences {
            let found = column("config_preferences").context("no options are stored")?;
            let found: Value = serde_json::from_str(found)?;
            ensure!(found == *wanted, "the options differ");
        }
        for (prefix, value) in &self.settings {
            ensure!(
                stored.settings.get(*prefix) == Some(value),
                "the setting {prefix} differs"
            );
        }
        ensure!(stored.wakeup == self.wakeup, "the wakeup differs");
        for wanted in &self.dispatches {
            let found = (stored.dispatches.iter()).find(|found| found.cmid == wanted.cmid);
            ensure!(
                found.is_some_and(|found| found.retired || !wanted.retired),
                "the record of a prompt differs"
            );
        }
        for wanted in &self.transfers {
            let found = stored.transfers.contains(wanted);
            ensure!(found, "the record of a draft's transfer differs");
        }
        Ok(())
    }
}

impl Store {
    /// Write the rows of a session that its actor still has, and compare them.
    /// A crash after this leaves the actor as owner, and the next try writes
    /// them again.
    ///
    /// # Errors
    /// When something differs afterwards. Then nothing is written.
    pub async fn give_back_session(&self, session: &str, back: &Back) -> Result<StoredSession> {
        let db = self.session_source()?;
        let moved = self.work_in_ledger(session).await?;
        let mut tx = sql::begin(&db.pool).await?;
        let mark = session_fence::open(&mut tx, session).await?;
        let preferences = (back.config_preferences.as_ref()).map(Value::to_string);
        let changed = sql::query(
            "UPDATE sessions SET queue=$2, drafts=$3, title=coalesce($4,title),
                 config_preferences=coalesce($5,config_preferences) WHERE id=$1",
        )
        .bind(session)
        .bind(serde_json::to_string(&back.queue)?)
        .bind(serde_json::to_string(&back.drafts)?)
        .bind(back.title.clone())
        .bind(preferences)
        .execute(&mut *tx)
        .await
        .context("write the row of a returned session")?;
        ensure!(changed.rows_affected() == 1, "the session is gone");
        mirror_sqlite(&mut tx, session).await?;
        for (prefix, value) in &back.settings {
            sql::query(
                "INSERT INTO settings(key,value) VALUES($1,$2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            )
            .bind(format!("{prefix}{session}"))
            .bind(value.to_string())
            .execute(&mut *tx)
            .await
            .context("write a setting of a returned session")?;
        }
        for dispatch in &back.dispatches {
            // The Hub recorded most of them when they left. It never sends one
            // again that is marked as retired.
            sql::query(
                "INSERT INTO prompt_dispatches(session_id,cmid,origin,trigger_origin,
                     dispatched_at_ms,undelivered_retired,dispatch_seq)
                 VALUES($1,$2,$3,$4,$5,$6,(SELECT coalesce(max(dispatch_seq),0)+1
                     FROM prompt_dispatches WHERE session_id=$1))
                 ON CONFLICT(session_id,cmid) DO UPDATE SET
                     undelivered_retired=max(undelivered_retired,excluded.undelivered_retired)",
            )
            .bind(session)
            .bind(&dispatch.cmid)
            .bind(serde_json::to_string(&dispatch.origin)?)
            .bind(serde_json::to_string(&dispatch.sender)?)
            .bind(dispatch.at_ms)
            .bind(i64::from(dispatch.retired))
            .execute(&mut *tx)
            .await
            .context("write a prompt of a returned session")?;
        }
        for transfer in &back.transfers {
            sql::query(
                "INSERT INTO session_draft_transfers(transfer_id,session_id,record,
                     answered_at_ms,ended_at_ms) VALUES($1,$2,$3,$4,$5)
                 ON CONFLICT DO NOTHING",
            )
            .bind(&transfer.id)
            .bind(session)
            .bind(&transfer.record)
            .bind(transfer.answered_at_ms)
            .bind(transfer.ended_at_ms)
            .execute(&mut *tx)
            .await
            .context("write a transfer of a returned session")?;
        }
        sql::query("DELETE FROM scheduled_wakeups WHERE session_id=$1")
            .bind(session)
            .execute(&mut *tx)
            .await
            .context("take the old wakeup of a returned session")?;
        if let Some((at_ms, prompt)) = &back.wakeup {
            sql::query(
                "INSERT INTO scheduled_wakeups(session_id,fire_at_ms,prompt) VALUES($1,$2,$3)",
            )
            .bind(session)
            .bind(at_ms)
            .bind(prompt)
            .execute(&mut *tx)
            .await
            .context("write the wakeup of a returned session")?;
        }
        let stored = read(&mut tx, session, &moved).await?;
        let stored = stored.context("the session is gone")?;
        back.check(&stored)?;
        session_fence::close(&mut tx, session, &mark).await?;
        sql::commit(tx).await?;
        Ok(stored)
    }
}
