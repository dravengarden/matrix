//! A session that begins at its actor. The Hub never has it.
//!
//! What the actor gets is stored before the session is registered, together with
//! the mark "held". Then comes the registration, then the commit in the ledger that
//! decides, and then the mark "moved" in place of the plan. A start that finds a plan
//! goes on from there. A release that does not know plans leaves the session held,
//! as it does with every mark of that kind.
use std::collections::BTreeMap;

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(any(test, feature = "test-support"))]
use super::faults;
use super::{Mark, Owner, Store, ask, begin, hold::now_ms, sql, write_mark};
use crate::{
    actor_ledger::Ledger,
    model::QueuedMessage,
    store::{StorageBackend, session_export::PROVIDERS},
};

pub mod keyed;

/// Why such a session is held. A mark with other words is of another kind, and a
/// person decides about it.
pub const REASON: &str = "this session is being created";

/// The key in `settings` of the switch of one Provider, whose name follows.
const BEGIN: &str = "session_ledger:begin:";

/// The first time that this session is with an actor.
const FIRST: u64 = 1;

/// Everything that the actor of a new session gets.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub title: String,
    pub preferences: Value,
    pub paused: bool,
    /// The first prompt, under the message ID that it has for good.
    pub prompt: Option<QueuedMessage>,
    pub drafts: Vec<QueuedMessage>,
}

impl Plan {
    /// The creation was interrupted. Nobody knows whether the tools and permissions
    /// that the owner chose are complete, so the first prompt waits for a person.
    #[must_use]
    pub fn interrupted(mut self) -> Self {
        self.drafts.splice(0..0, self.prompt.take());
        self
    }
}

impl Mark {
    fn being_created() -> Self {
        Self::Held {
            reason: REASON.to_owned(),
        }
    }

    fn is_being_created(&self) -> bool {
        *self == Self::being_created()
    }
}

/// Whether the start may finish this birth. The ledger is asked again before
/// anything is written.
pub(super) fn may_finish(mark: Option<&Mark>, owner: Option<Owner>) -> bool {
    mark.is_some_and(Mark::is_being_created)
        && matches!(owner, None | Some(Owner::Hub | Owner::Actor(FIRST)))
}

impl Store {
    /// The Providers whose new sessions begin at their actors.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn beginning_at_actors(&self) -> Result<Vec<&'static str>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(Vec::new());
        };
        let mut found = Vec::new();
        for &provider in PROVIDERS {
            let query = "SELECT EXISTS(SELECT 1 FROM settings WHERE key=$1 AND value='true')";
            let on: bool = sql::query_scalar(query)
                .bind(format!("{BEGIN}{provider}"))
                .fetch_one(&db.pool)
                .await?;
            found.extend(on.then_some(provider));
        }
        Ok(found)
    }

    /// A person switches it. It decides only about sessions that are created from
    /// now on.
    ///
    /// # Errors
    /// For a Provider whose sessions do not move, or when nothing was stored.
    pub async fn begin_at_actors(&self, provider: &str, on: bool) -> Result<()> {
        ensure!(
            !on || PROVIDERS.contains(&provider),
            "a session of {provider} does not begin at an actor"
        );
        let query = "INSERT INTO settings (key, value) VALUES ($1, $2) \
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value";
        sql::query(query)
            .bind(format!("{BEGIN}{provider}"))
            .bind(on.to_string())
            .execute(&self.marks_in()?.pool)
            .await
            .context("store where new sessions begin")?;
        Ok(())
    }

    /// Store the plan of a session that is not registered yet. `provider` has to
    /// be one whose sessions may be with an actor.
    ///
    /// # Errors
    /// Nothing was written. Another creation may have this ID.
    pub async fn plan_birth(&self, session: &str, provider: &str, plan: &Plan) -> Result<()> {
        ensure!(
            PROVIDERS.contains(&provider),
            "a session of {provider} does not begin at an actor"
        );
        self.save_birth(session, serde_json::to_string(plan)?).await
    }

    async fn save_birth(&self, session: &str, plan: String) -> Result<()> {
        let mut tx = begin(self.marks_in()?).await?;
        let used: bool = sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1) \
             OR EXISTS(SELECT 1 FROM settings WHERE key=$2)",
        )
        .bind(session)
        .bind(format!("{}{session}", super::MARK))
        .fetch_one(&mut *tx)
        .await?;
        ensure!(!used, "there is a session with this ID");
        sql::query("INSERT INTO session_births(session_id,plan,planned_at_ms) VALUES ($1,$2,$3)")
            .bind(session)
            .bind(plan)
            .bind(now_ms())
            .execute(&mut *tx)
            .await
            .context("store the plan of a new session")?;
        write_mark(&mut tx, session, Some(&Mark::being_created())).await?;
        sql::commit(tx).await?;
        Ok(())
    }

    /// The registration was refused. True if the plan is gone, false if there is a
    /// session with this ID, which then keeps it.
    ///
    /// # Errors
    /// The next start asks again.
    pub async fn drop_birth(&self, session: &str) -> Result<bool> {
        let mut tx = begin(self.marks_in()?).await?;
        let dropped = drop_unregistered(&mut tx, session).await?;
        sql::commit(tx).await?;
        Ok(dropped)
    }

    /// The plans of sessions that no actor has yet, as far as the main Store
    /// knows. One that cannot be read says why.
    ///
    /// # Errors
    /// When the table cannot be read.
    pub async fn births(&self) -> Result<BTreeMap<String, Result<Plan, String>>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(BTreeMap::new());
        };
        let rows: Vec<(String, String)> =
            sql::query_as("SELECT session_id, plan FROM session_births")
                .fetch_all(&db.pool)
                .await
                .context("read the sessions that are being created")?;
        let plan = |plan: String| {
            keyed::decode(&plan)
                .map_err(|error| format!("the plan of this session cannot be read: {error}"))
        };
        let rows = rows.into_iter().map(|(id, text)| (id, plan(text)));
        Ok(rows.collect())
    }

    /// Before a start looks at the marks: take away what belongs to a session that
    /// was never registered. The sessions with a plan are returned.
    pub(super) async fn settle_births(&self) -> Result<Vec<String>> {
        let births = self.births().await?;
        let mut open = Vec::new();
        for id in births.into_keys() {
            if self.drop_birth(&id).await? {
                tracing::info!(session = id, "a session was planned and never registered");
            } else {
                open.push(id);
            }
        }
        Ok(open)
    }

    /// Give a new session to its actor. `commit` stores everything in the ledger,
    /// and in the same commit makes the actor its owner. It is not called when the
    /// ledger has done that before.
    ///
    /// # Errors
    /// Without an actor in the ledger the plan stays, and this can be called again.
    pub async fn give_birth<F: Future<Output = Result<()>> + Send>(
        &self,
        ledger: &Ledger,
        session: &str,
        commit: impl FnOnce(u64) -> F + Send,
    ) -> Result<()> {
        let mark = self.session_marks().await?.remove(session);
        ensure!(
            mark.as_ref().is_some_and(Mark::is_being_created),
            "this session is not being created"
        );
        // It had an actor once, which came back to the Hub.
        let before = ask(ledger, session).await?;
        let done = match before {
            (Owner::Hub, 0) => {
                #[cfg(any(test, feature = "test-support"))]
                faults::hit("before the birth commit")?;
                let done = commit(FIRST).await;
                #[cfg(any(test, feature = "test-support"))]
                faults::hit("after the birth commit")?;
                done
            }
            (Owner::Actor(FIRST), _) => Ok(()),
            (_, times) => bail!("the ledger knows {times} moves of this new session"),
        };
        if ask(ledger, session).await? != (Owner::Actor(FIRST), FIRST) {
            done?;
            bail!("the commit made no actor the owner of the session");
        }
        if let Err(error) = done {
            let error = format!("{error:#}");
            tracing::warn!(
                session,
                error,
                "the session began, and its commit reported an error"
            );
        }
        let mut tx = begin(self.marks_in()?).await?;
        let mark = Mark::Moved { generation: FIRST };
        write_mark(&mut tx, session, Some(&mark)).await?;
        let gone = sql::query("DELETE FROM session_births WHERE session_id=$1")
            .bind(session)
            .execute(&mut *tx)
            .await?;
        ensure!(gone.rows_affected() == 1, "the plan of the session is gone");
        sql::commit(tx).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the birth mark")?;
        Ok(())
    }
}

/// Take plan and mark away, unless the session is registered.
async fn drop_unregistered(db: &mut sqlx::SqliteConnection, session: &str) -> Result<bool> {
    let registered: bool = sql::query_scalar("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1)")
        .bind(session)
        .fetch_one(&mut *db)
        .await?;
    if registered {
        return Ok(false);
    }
    sql::query("DELETE FROM session_births WHERE session_id=$1")
        .bind(session)
        .execute(&mut *db)
        .await?;
    let mark = serde_json::to_string(&Mark::being_created())?;
    let marked: bool =
        sql::query_scalar("SELECT EXISTS(SELECT 1 FROM settings WHERE key=$1 AND value=$2)")
            .bind(format!("{}{session}", super::MARK))
            .bind(mark)
            .fetch_one(&mut *db)
            .await?;
    if marked {
        write_mark(db, session, None).await?;
    }
    Ok(true)
}
