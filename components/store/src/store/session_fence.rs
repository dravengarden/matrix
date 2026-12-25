//! The rows that a session leaves behind when it goes to an actor in the Home
//! ledger. While the main Store has a mark of the move, triggers refuse every
//! change of them, whoever writes and whatever release runs. One statement that
//! nobody thought of therefore fails, and does not write into a queue that
//! nobody reads.
//!
//! Fenced is what only the owner of the queue may change. The Hub goes on
//! writing everything else about the session: its worker, its transcript, its
//! place and the evidence of its prompts. No setting is fenced either. The Hub
//! still notes there how a worker stopped, and the way back writes them anew.
use anyhow::{Context as _, Result, ensure};
use sqlx::SqliteConnection;

use super::sql;

/// The key of the mark in `settings`; the session ID follows.
pub(in crate::store) const MARK: &str = "session_ledger:session:";

/// What the triggers say. The writer of the Hub looks for it.
const REFUSAL: &str = "this session has left the main Store";

/// The columns of `sessions` that only the owner of the queue changes.
pub(in crate::store) const COLUMNS: [&str; 4] = ["queue", "drafts", "title", "config_preferences"];

/// Tables with rows of a session that the owner of its queue decides about. A
/// row that is there may go, because all of them were settled before the move.
pub(in crate::store) const TABLES: [&str; 2] = ["session_draft_transfers", "scheduled_wakeups"];

/// New work of a session starts with a row here, and the session is named in
/// one of these columns. A row that is there may change and go, so that nothing
/// is kept from its end. `session_work_leases` is no such table: its owner
/// writes it anew at a start, for work that did start. `take_work_lease` asks
/// for the mark itself.
pub(in crate::store) const WORK: [(&str, &[&str]); 9] = [
    (
        "managed_agent_calls",
        &["parent_session_id", "child_session_id"],
    ),
    ("managed_call_approvals", &["parent_session_id"]),
    ("background_commands", &["session_id"]),
    (
        "subagent_sessions",
        &["parent_session_id", "child_session_id"],
    ),
    ("swarms", &["coordinator_session_id"]),
    ("swarm_members", &["session_id"]),
    ("workflows", &["parent_session_id"]),
    ("workflow_agents", &["parent_session_id", "session_id"]),
    ("peer_watches", &["sender", "target"]),
];

/// Whether the session of `$1` has a mark. PostgreSQL never has one. Ask in the
/// transaction that would start the work, so that the caller gets a reason and
/// not the error of a trigger.
pub(in crate::store) const HAS_LEFT: &str = "SELECT EXISTS(SELECT 1 FROM settings \
     WHERE key = 'session_ledger:session:' || CAST($1 AS TEXT))";

/// The code and the text of a refusal of new work.
pub const HAS_MOVED: &str = "session_has_moved";
pub const NO_NEW_WORK: &str = "this session has moved to the new session store, which cannot \
     start calls, subagents, workflows or watches yet; nothing was started";
/// No command either, because only the actor of a session grants a lease.
pub const NOBODY_HAS_IT: &str = "this session is moving, or somebody has to look at it first; \
     no command was started";

/// Whether this write failed because its session has left the main Store.
#[must_use]
pub fn is_fenced_session_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        matches!(cause.downcast_ref::<sqlx::Error>(), Some(sqlx::Error::Database(db))
            if db.message().contains(REFUSAL))
    })
}

/// Create the triggers. They do nothing for a session without a mark. Call this
/// in the transaction that writes the first mark of a move.
///
/// # Errors
/// When the database refuses a trigger.
pub async fn install(db: &mut SqliteConnection) -> Result<()> {
    let create = |name: &str, on: &str, id: &str, also: &str| {
        format!(
            "CREATE TRIGGER IF NOT EXISTS {name}_session_moved BEFORE {on} \
             WHEN {also}EXISTS (SELECT 1 FROM settings WHERE key = '{MARK}' || {id}) \
             BEGIN SELECT RAISE(ABORT, '{REFUSAL}'); END"
        )
    };
    let changed = COLUMNS.map(|column| format!("NEW.{column} IS NOT OLD.{column}"));
    let mut triggers = vec![
        create(
            "sessions_update",
            &format!("UPDATE OF {} ON sessions", COLUMNS.join(", ")),
            "OLD.id",
            &format!("({}) AND ", changed.join(" OR ")),
        ),
        create("sessions_delete", "DELETE ON sessions", "OLD.id", ""),
    ];
    for table in TABLES {
        for change in ["INSERT", "UPDATE"] {
            let name = format!("{table}_{}", change.to_lowercase());
            let on = format!("{change} ON {table}");
            triggers.push(create(&name, &on, "NEW.session_id", ""));
        }
    }
    for (table, columns) in WORK {
        for column in columns {
            let name = format!("{table}_new_{column}");
            let on = format!("INSERT ON {table}");
            triggers.push(create(&name, &on, &format!("NEW.{column}"), ""));
        }
    }
    // A handoff gives an open watch to another session: new work for that one.
    triggers.push(create(
        "peer_watches_handoff",
        "UPDATE OF sender ON peer_watches",
        "NEW.sender",
        "NEW.sender IS NOT OLD.sender AND ",
    ));
    for trigger in triggers {
        sql::query(&trigger)
            .execute(&mut *db)
            .await
            .context("fence the rows of moved sessions")?;
    }
    Ok(())
}

/// Take the fence of one session away. Only for the transaction that writes its
/// rows anew, or removes them, and no other writer sees it: put the fence back
/// with [`close`] before the commit, unless the session is gone.
///
/// # Errors
/// When the session has no fence.
pub async fn open(db: &mut SqliteConnection, session: &str) -> Result<String> {
    let mark = sql::query_scalar("DELETE FROM settings WHERE key = $1 RETURNING value")
        .bind(format!("{MARK}{session}"))
        .fetch_optional(db)
        .await
        .context("open the fence of a session")?;
    mark.context("this session has no fence")
}

/// How a transaction that records new work stands to the fence of its session.
#[must_use]
pub(in crate::store) enum Pass {
    /// The session is not an actor's.
    NoFence,
    /// Its actor has granted a lease. `fence_again` puts the fence back.
    Open(String),
    /// It moves, is held, or has granted nothing.
    Refused,
}

impl super::SqliteStorage {
    /// Let the row of leased work in. Without a lease the fence stays closed.
    pub(in crate::store) async fn pass_fence(
        tx: &mut SqliteConnection,
        session: &str,
        leased: bool,
    ) -> Result<Pass> {
        let left: bool = sql::query_scalar(HAS_LEFT)
            .bind(session)
            .fetch_one(&mut *tx)
            .await?;
        if !left {
            return Ok(Pass::NoFence);
        }
        if !leased {
            return Ok(Pass::Refused);
        }
        let mark = open(tx, session).await?;
        if super::session_marks::has_moved(&mark) {
            return Ok(Pass::Open(mark));
        }
        close(tx, session, &mark).await?;
        Ok(Pass::Refused)
    }

    pub(in crate::store) async fn fence_again(
        tx: &mut SqliteConnection,
        session: &str,
        pass: Pass,
    ) -> Result<()> {
        match pass {
            Pass::Open(mark) => close(tx, session, &mark).await,
            Pass::NoFence | Pass::Refused => Ok(()),
        }
    }
}

/// No session of PostgreSQL ever has an actor.
#[allow(clippy::unused_async, reason = "the same calls for both databases")]
impl super::PostgresStorage {
    pub(in crate::store) async fn pass_fence(
        _: &mut sqlx::PgConnection,
        _: &str,
        _: bool,
    ) -> Result<Pass> {
        Ok(Pass::NoFence)
    }

    pub(in crate::store) async fn fence_again(
        _: &mut sqlx::PgConnection,
        _: &str,
        _: Pass,
    ) -> Result<()> {
        Ok(())
    }
}

/// Put back the fence that [`open`] took away.
///
/// # Errors
/// When the session has another one.
pub async fn close(db: &mut SqliteConnection, session: &str, mark: &str) -> Result<()> {
    let put =
        sql::query("INSERT INTO settings (key, value) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(format!("{MARK}{session}"))
            .bind(mark)
            .execute(db)
            .await
            .context("close the fence of a session")?;
    ensure!(put.rows_affected() == 1, "this session has another fence");
    Ok(())
}

#[cfg(test)]
#[path = "session_fence_tests.rs"]
mod tests;

#[cfg(any(test, feature = "test-support"))]
impl super::Store {
    /// Fence a session as a move does.
    pub async fn fence_session_for_test(&self, session: &str) -> Result<()> {
        let super::StorageBackend::Sqlite(db) = &self.backend else {
            anyhow::bail!("only a SQLite Store has a fence")
        };
        let mut tx = sql::begin(&db.pool).await?;
        install(&mut tx).await?;
        close(&mut tx, session, "{}").await?;
        sql::commit(tx).await?;
        Ok(())
    }
}
