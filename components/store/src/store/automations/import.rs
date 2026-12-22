//! The rows an earlier release kept, for the one-way import into the actors.
//! Nothing here or elsewhere writes to these tables any more.
use anyhow::{Context as _, Result};

use super::types::{
    ApprovalChallengeRecord, AutomationMachineFenceRecord, AutomationRecord,
    AutomationRevisionRecord, AutomationRunRecord, OperationReceiptRecord,
};
use super::{BindingCopy, StorageBackend, Store};
use crate::store::observed_sql as sql;

pub struct LegacyAutomation {
    pub revisions: Vec<(AutomationRevisionRecord, Option<BindingCopy>)>,
    pub runs: Vec<AutomationRunRecord>,
    /// Open challenges, each with the hash of its token.
    pub challenges: Vec<(ApprovalChallengeRecord, String)>,
    /// Stops that no Machine has confirmed.
    pub fences: Vec<AutomationMachineFenceRecord>,
    pub automation: AutomationRecord,
}

macro_rules! rows {
    ($store:expr, $type:ty, $query:literal $(, $bind:expr)*) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => sql::query_as::<_, $type>($query)$(.bind($bind))*.fetch_all(&db.pool).await,
            StorageBackend::Sqlite(db) => sql::query_as::<_, $type>($query)$(.bind($bind))*.fetch_all(&db.pool).await,
        }
        .context("read legacy automations")?
    };
}

type Grant = (String, String, String, i64, Option<i64>);

impl Store {
    pub async fn legacy_automations(&self) -> Result<Vec<LegacyAutomation>> {
        let mut found = Vec::new();
        for automation in rows!(
            self,
            AutomationRecord,
            "SELECT * FROM automations ORDER BY id"
        ) {
            let id = &automation.id;
            let mut revisions = Vec::new();
            for revision in rows!(
                self,
                AutomationRevisionRecord,
                "SELECT * FROM automation_revisions WHERE automation_id=$1 ORDER BY revision_seq",
                id
            ) {
                let copy = self.legacy_grant(&revision).await?;
                revisions.push((revision, copy));
            }
            found.push(LegacyAutomation {
                revisions,
                runs: self.legacy_runs(id).await?,
                challenges: self.legacy_challenges(id).await?,
                fences: rows!(
                    self,
                    AutomationMachineFenceRecord,
                    "SELECT f.* FROM automation_machine_fences f JOIN automation_runs r ON r.id=f.run_id WHERE r.automation_id=$1 AND f.state='pending' ORDER BY f.created_at_ms",
                    id
                ),
                automation,
            });
        }
        Ok(found)
    }

    async fn legacy_runs(&self, automation: &str) -> Result<Vec<AutomationRunRecord>> {
        Ok(rows!(
            self,
            AutomationRunRecord,
            "SELECT * FROM automation_runs WHERE automation_id=$1 ORDER BY created_at_ms,id",
            automation
        ))
    }

    /// The open challenges, each with the hash of its token.
    async fn legacy_challenges(
        &self,
        automation: &str,
    ) -> Result<Vec<(ApprovalChallengeRecord, String)>> {
        let open = rows!(
            self,
            ApprovalChallengeRecord,
            "SELECT * FROM automation_approval_challenges WHERE automation_id=$1 AND state='pending' ORDER BY created_at_ms,challenge_id",
            automation
        );
        let mut challenges = Vec::new();
        for challenge in open {
            let token = rows!(
                self,
                (String,),
                "SELECT token_sha256 FROM automation_approval_challenges WHERE challenge_id=$1",
                &challenge.challenge_id
            );
            let (token,) = token
                .into_iter()
                .next()
                .context("missing challenge token")?;
            challenges.push((challenge, token));
        }
        Ok(challenges)
    }

    async fn legacy_grant(
        &self,
        revision: &AutomationRevisionRecord,
    ) -> Result<Option<BindingCopy>> {
        let found = rows!(self, Grant, "SELECT s.payload,s.digest,s.agent_id,s.agent_revision,b.source_agent_revision
            FROM automation_revision_bindings b JOIN binding_snapshots s ON s.id=b.snapshot_id AND s.owner_user_id=b.owner_user_id
            WHERE b.revision_id=$1", &revision.id);
        let Some((payload, digest, agent_id, agent_revision, source)) = found.into_iter().next()
        else {
            return Ok(None);
        };
        let agent = self
            .agent_revision(&revision.owner_user_id, &agent_id, agent_revision)
            .await?
            .context("missing Agent revision of a binding")?;
        Ok(Some(BindingCopy {
            payload,
            digest,
            agent_id,
            agent_revision,
            source: source.unwrap_or(agent_revision),
            agent,
        }))
    }

    pub async fn legacy_automation_receipts(
        &self,
        owner: &str,
    ) -> Result<Vec<OperationReceiptRecord>> {
        Ok(rows!(
            self,
            OperationReceiptRecord,
            "SELECT * FROM automation_operation_receipts WHERE owner_user_id=$1 ORDER BY created_at_ms,operation_id",
            owner
        ))
    }
}
