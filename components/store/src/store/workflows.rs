//! Read legacy child identities without restoring a workflow runner.
pub mod ledger;

use super::{
    NoticeDeliveryState, StorageBackend, Store,
    ledger_place::{from_place, main},
    notices::{ledger::NoticeTables, reads},
    observed_sql as sql,
};
use anyhow::Result;
use ledger::WorkflowTables;

#[derive(Clone, Copy, Default)]
pub struct Load {
    /// They have a turn.
    pub active: i64,
    /// Not over, or not cleaned up.
    pub total: i64,
    /// One of them works or is being stopped.
    pub progressing: bool,
}

impl Store {
    /// Unfinished runs, including runs whose children still need cleanup.
    /// Startup only reports them. Revocation must wait for positive evidence.
    pub async fn legacy_workflow_holds(&self, account: Option<&str>) -> Result<Vec<String>> {
        let filter = account.map(str::to_owned);
        from_place!(
            self,
            WorkflowTables,
            {
                let query = "SELECT workflow_id FROM workflows
                    WHERE (CAST($1 AS TEXT) IS NULL OR provider_account_id=$1)
                    AND (state IN ('starting','running','cancelling') OR cleanup_state <> 'confirmed')
                    UNION SELECT workflow_id FROM workflow_agents
                    WHERE (CAST($1 AS TEXT) IS NULL OR provider_account_id=$1)
                    AND (state NOT IN ('killed','failed') OR cleanup_state <> 'confirmed')
                    ORDER BY workflow_id";
                Ok(main!(
                    self,
                    db,
                    sql::query_scalar(query)
                        .bind(account)
                        .fetch_all(&db.pool)
                        .await?
                ))
            },
            move |db| {
                let mut stmt = db.prepare(
                    "SELECT workflow FROM core_workflows_runs
                    WHERE held AND (?1 IS NULL OR account=?1)
                    UNION SELECT workflow FROM core_workflows_agents
                    WHERE held AND (?1 IS NULL OR account=?1) ORDER BY workflow",
                )?;
                let rows = stmt.query_map([filter], |row| row.get(0))?;
                Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
            }
        )
    }

    /// Recover the original text of an old notice without trusting a worker echo.
    pub async fn legacy_workflow_notice(
        &self,
        session: &str,
        id: &str,
    ) -> Result<Option<(NoticeDeliveryState, String)>> {
        let key = (session.to_owned(), id.to_owned());
        from_place!(
            self,
            NoticeTables,
            {
                let query = "SELECT state, notice_text FROM workflow_notices
                             WHERE parent_session_id = $1 AND completion_id = $2";
                let row: Option<(String, String)> = main!(
                    self,
                    db,
                    sql::query_as(query)
                        .bind(session)
                        .bind(id)
                        .fetch_optional(&db.pool)
                        .await?
                );
                row.map(|(state, text)| Ok((NoticeDeliveryState::parse(&state)?, text)))
                    .transpose()
            },
            move |db| reads::workflow_payload(db, &key.0, &key.1)
        )
    }

    /// Whether this session is an agent of a workflow.
    pub async fn session_is_workflow_agent(&self, session_id: &str) -> Result<bool> {
        let session = session_id.to_owned();
        from_place!(
            self,
            WorkflowTables,
            self.is_workflow_agent_in_main(session_id).await,
            move |db| {
                let sql = "SELECT EXISTS(SELECT 1 FROM core_workflows_agents WHERE session=?)";
                Ok(db.query_row(sql, [&session], |row| row.get(0))?)
            }
        )
    }

    async fn is_workflow_agent_in_main(&self, session_id: &str) -> Result<bool> {
        Ok(super::eval_sources::read_source!(
            self,
            |pool, _postgres| {
                sql::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM workflow_agents WHERE session_id = $1)",
                )
                .bind(session_id)
                .fetch_one(pool)
                .await
            }
        )?)
    }
}
