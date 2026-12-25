//! The work that the Home ledger has, as the view `session_work` shows the rest.
//!
//! The old rows of a domain that has moved do not change any more, so they say
//! nothing. [`WORK_HERE`] leaves them out of each query over the view, in the same
//! transaction. While a move runs they still count.
use std::collections::{HashMap, HashSet};

use anyhow::Result;
use rusqlite::params;

use super::SessionWorkRow;
use crate::{
    actor_ledger::Connection,
    store::{
        StorageBackend, Store,
        ledger_place::Domain,
        managed_calls::ledger::CallTables,
        notices::{ledger::NoticeTables, watches::WatchTables},
        observed_sql as sql,
        tasks::TaskTables,
        workflows::ledger::WorkflowTables,
    },
};

/// `session_work` with the name `work`: only rows that the main Store decides about.
macro_rules! work_here {
    () => {
        " AND NOT EXISTS (SELECT 1 FROM agent_api_operations AS moved \
         WHERE moved.owner_user_id = 'matrix.moved' AND moved.parent_session_id = '' \
           AND moved.request_hash LIKE 'moved%' AND moved.operation_id = CASE work.work_kind \
             WHEN 'managed_call' THEN 'calls' \
             WHEN 'pending_approval' THEN 'calls' \
             WHEN 'background_command' THEN 'tasks' \
             WHEN 'workflow' THEN 'workflows' \
             WHEN 'peer_watch' THEN 'watches' \
             WHEN 'managed_call_notice' THEN 'notices' \
             WHEN 'background_command_notice' THEN 'notices' \
             WHEN 'workflow_notice' THEN 'notices' \
             WHEN 'peer_notice' THEN 'notices' \
             WHEN 'approval_notice' THEN 'notices' \
           END)"
    };
}
pub(in crate::store) use work_here;

/// How many of the domains the ledger has for good. Work is read there first, and then
/// here in a transaction. If a move came between the two, this is another number, and
/// nobody saw all of the work.
pub(in crate::store) const MOVED: &str = "(SELECT COUNT(*) FROM agent_api_operations \
    WHERE owner_user_id = 'matrix.moved' AND parent_session_id = '' AND request_hash LIKE 'moved%' \
      AND operation_id IN ('calls', 'tasks', 'workflows', 'watches', 'notices'))";

/// The work that the ledger has.
#[derive(Debug, Default)]
pub(in crate::store) struct MovedWork {
    pub rows: Vec<SessionWorkRow>,
    /// How many domains the ledger had, see [`MOVED`].
    pub domains: i64,
}

impl MovedWork {
    pub fn blocks_trash(&self, session: &str) -> bool {
        let mut rows = self.rows.iter();
        rows.any(|row| row.blocks_trash && row.session_id == session)
    }

    /// The sessions that it keeps from being purged.
    pub fn keeps(&self) -> HashSet<&str> {
        let rows = self.rows.iter().filter(|row| row.blocks_purge);
        rows.map(|row| row.session_id.as_str()).collect()
    }
}

/// Each query gives the session, the kind, the ID, the role, the stage, and whether
/// it blocks the Trash and the purge. `?1` is a session, or NULL for all, and `?2`
/// the time.
const CALLS: &str = "
    SELECT parent,'managed_call',call,'owner','active',1,1
        FROM core_calls_records WHERE active AND (?1 IS NULL OR parent=?1)
    UNION ALL
    SELECT child,'managed_call',call,'participant','active',1,1
        FROM core_calls_records WHERE active AND (?1 IS NULL OR child=?1)
    UNION ALL
    SELECT parent,'pending_approval',approval,'owner',
           CASE WHEN state='waiting' THEN 'active' ELSE 'pre_admission' END,1,1
        FROM core_calls_approvals
        WHERE live AND (?1 IS NULL OR parent=?1)
          AND (state='waiting' AND expires_at_ms>?2
               OR json_extract(entry,'$.deferred_dispatch_state')='pending')";

const TASKS: &str = "
    SELECT session,'background_command',command,'owner',
           CASE WHEN active THEN 'active' ELSE 'cleanup' END,active,1
        FROM core_tasks_commands WHERE held AND (?1 IS NULL OR session=?1) AND ?2=?2";

const WORKFLOWS: &str = "
    SELECT parent,'workflow',workflow,'owner',
           CASE WHEN json_extract(entry,'$.run.record.state')
                   IN ('starting','running','cancelling')
               THEN 'active' ELSE 'cleanup' END,1,1
        FROM core_workflows_runs WHERE held AND (?1 IS NULL OR parent=?1) AND ?2=?2
    UNION ALL
    SELECT CASE role WHEN 'owner' THEN parent ELSE session END,'workflow',agent,role,
           CASE WHEN json_extract(agents.entry,'$.state') IN ('killed','failed')
               THEN 'cleanup' ELSE 'active' END,1,1
        FROM core_workflows_agents AS agents JOIN core_workflows_runs AS runs USING(workflow)
        JOIN (SELECT 'owner' AS role UNION ALL SELECT 'participant')
        WHERE agents.held
          AND (?1 IS NULL OR CASE role WHEN 'owner' THEN parent ELSE session END=?1)";

/// The view names a watch by its Controller too. In the ledger it has none.
const WATCHES: &str = "
    SELECT CASE role WHEN 'owner' THEN sender ELSE target END,'peer_watch',
           sender||'|'||target||'|'||prompt,role,
           CASE WHEN result IS NULL AND NOT offered THEN 'active' ELSE 'notice' END,
           role='owner' OR (result IS NULL AND NOT offered),1
        FROM core_watches_rows JOIN (SELECT 'owner' AS role UNION ALL SELECT 'participant')
        WHERE (?1 IS NULL OR CASE role WHEN 'owner' THEN sender ELSE target END=?1) AND ?2=?2";

/// The kind comes from the ID.
const NOTICES: &str = "
    SELECT session,
           CASE substr(notice,1,instr(notice,':'))
               WHEN 'call-notice:' THEN 'managed_call_notice'
               WHEN 'bg-command-notice:' THEN 'background_command_notice'
               WHEN 'workflow-notice:' THEN 'workflow_notice'
               WHEN 'approval-notice:' THEN 'approval_notice'
               ELSE 'peer_notice' END,
           notice,'owner','notice',state IN ('enqueued','accepted'),0
        FROM core_notices_rows
        WHERE state<>'consumed' AND (?1 IS NULL OR session=?1) AND ?2=?2
          AND (state IN ('enqueued','accepted') OR reason='dispatch_unconfirmed'
               OR reason IN ('worker_stopped','turn_unconfirmed') AND echo_seq IS NOT NULL)";

fn rows(
    db: &Connection,
    query: &str,
    session: Option<&str>,
    now_ms: i64,
) -> Result<Vec<SessionWorkRow>> {
    let mut query = db.prepare_cached(query)?;
    let all = query.query_map(params![session, now_ms], |row| {
        Ok(SessionWorkRow {
            session_id: row.get(0)?,
            work_kind: row.get(1)?,
            work_id: row.get(2)?,
            role: row.get(3)?,
            stage: row.get(4)?,
            blocks_trash: row.get(5)?,
            blocks_purge: row.get(6)?,
            pins_restore: true,
        })
    })?;
    Ok(all.collect::<Result<_, _>>()?)
}

/// All of it, whatever session it is of. All five domains have to be there. An approval
/// that nobody has let run out yet counts.
pub(in crate::store) fn all_in_ledger(db: &Connection) -> Result<Vec<SessionWorkRow>> {
    let mut all = Vec::new();
    for query in [CALLS, TASKS, WORKFLOWS, WATCHES, NOTICES] {
        all.extend(rows(db, query, None, i64::MIN)?);
    }
    Ok(all)
}

impl Store {
    async fn work_of<D: Domain>(
        &self,
        query: &'static str,
        session: Option<&str>,
        now_ms: i64,
        all: &mut MovedWork,
    ) -> Result<()> {
        let stay = self.stay::<D>().await?;
        if let Some(home) = stay.home() {
            let session = session.map(str::to_owned);
            let read = move |db: &_| rows(db, query, session.as_deref(), now_ms);
            all.rows.extend(home.read::<D, _>(read).await?);
            all.domains += 1;
        }
        Ok(())
    }

    /// The work of one session, or of all, that the ledger has. An approval that has
    /// run out at `now_ms` is none.
    ///
    /// # Errors
    /// When one of the places is lost or cannot be read. Then nobody knows whether a
    /// session has work.
    pub(in crate::store) async fn moved_work(
        &self,
        session: Option<&str>,
        now_ms: i64,
    ) -> Result<MovedWork> {
        let mut all = MovedWork::default();
        self.work_of::<CallTables>(CALLS, session, now_ms, &mut all)
            .await?;
        self.work_of::<TaskTables>(TASKS, session, now_ms, &mut all)
            .await?;
        self.work_of::<WorkflowTables>(WORKFLOWS, session, now_ms, &mut all)
            .await?;
        self.work_of::<WatchTables>(WATCHES, session, now_ms, &mut all)
            .await?;
        self.work_of::<NoticeTables>(NOTICES, session, now_ms, &mut all)
            .await?;
        if all.rows.is_empty() {
            return Ok(all);
        }
        let sessions: HashSet<&str> = all.rows.iter().map(|row| row.session_id.as_str()).collect();
        let known = self.crashed_or_deleted(&sessions).await?;
        for row in &mut all.rows {
            let state = known.get(&row.session_id).copied();
            match row.stage.as_str() {
                // Nobody brings a deleted session back to tell it something.
                "notice" if row.work_kind != "peer_watch" => {
                    row.pins_restore = state.is_some_and(|(_, deleted)| !deleted);
                }
                // The turn of a session that is gone does not end any more.
                "active" if row.work_kind == "peer_watch" && row.role == "participant" => {
                    row.blocks_trash = state.is_some_and(|(crashed, _)| !crashed);
                }
                _ => {}
            }
        }
        Ok(all)
    }

    /// Of these sessions, as far as there are any.
    async fn crashed_or_deleted(
        &self,
        sessions: &HashSet<&str>,
    ) -> Result<HashMap<String, (bool, bool)>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            unreachable!("only a SQLite Store has a ledger");
        };
        let query = "SELECT id, status = 'crashed', deleted_at_ms IS NOT NULL FROM sessions \
             WHERE id IN (SELECT value FROM json_each($1))";
        let all: Vec<(String, bool, bool)> = sql::query_as(query)
            .bind(serde_json::to_string(sessions)?)
            .fetch_all(&db.pool)
            .await?;
        let all = all.into_iter();
        Ok(all
            .map(|(id, crashed, deleted)| (id, (crashed, deleted)))
            .collect())
    }
}
