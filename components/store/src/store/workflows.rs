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
