//! The end of a revocation that began while the agents of a session were unknown, because
//! the ledger could not say them or one of them was about to change.
use super::{AGENTS_HERE, AgentRow, agent_stops, all_agents, session_targets};
use crate::provider_account::ProviderAccountId;
use crate::store::{
    StorageBackend, Store, observed_sql as sql, provider_accounts::Receipt,
    session_marks::agents::KNOWN,
};
use anyhow::{Context as _, Result, ensure};
use std::collections::BTreeSet;

/// The changes of an agent that have not ended, of every session of `$1`: the session and
/// the agent that it gets.
pub(in crate::store::provider_accounts) const ADVANCES: &str = "SELECT a.session_id,a.to_agent FROM session_agent_advances a JOIN sessions s ON s.id=a.session_id WHERE COALESCE(s.owner_user_id,CASE WHEN s.required_policy_schema=1 THEN 'local' END)=$1 AND a.phase NOT IN ('committed','aborted')";

/// The sessions that get an agent of this account.
pub(in crate::store::provider_accounts) fn to_account(
    advances: Vec<(String, serde_json::Value)>,
    account: &ProviderAccountId,
) -> impl Iterator<Item = String> {
    let to = advances.into_iter();
    to.filter(|(_, to)| to["provider_account_id"] == account.as_str())
        .map(|(session, _)| session)
}

impl Store {
    /// Add the agents to the plan that could not be read before. What nobody can read now
    /// either stays unknown, and so does a session whose row is gone. The recovery of
    /// revocations calls it again and again.
    ///
    /// # Errors
    /// When there is no such revocation, or the main Store fails.
    pub async fn find_revoked_agents(&self, owner: &str, operation: &str) -> Result<()> {
        macro_rules! find { ($db:expr, $capture:path) => {{
            let mut tx = sql::begin(&$db.pool).await?;
            let locked = sqlite_observe::query_origin("provider_accounts::unknown_agents", sql::query("UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1")
                .bind(owner).execute(&mut *tx)).await?;
            ensure!(locked.rows_affected() == 1, "account_unavailable");
            let value: String = sql::query_scalar("SELECT result FROM provider_account_operations WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(operation).fetch_one(&mut *tx).await?;
            let mut receipt: Receipt = serde_json::from_str(&value)?;
            let account = receipt.account_id.clone();
            let plan = receipt.revocation.as_mut().context("revocation_plan_missing")?;
            if !plan.has_unknown_agents() { return Ok(()); }
            let known = format!("{KNOWN} WHERE COALESCE(s.owner_user_id,CASE WHEN s.required_policy_schema=1 THEN 'local' END)=$1");
            let mut known: Vec<crate::store::session_marks::agents::Known> = sql::query_as(&known).bind(owner).fetch_all(&mut *tx).await?;
            // Nothing else is read again while the main Store is locked.
            known.retain(|(id, ..)| plan.agents_unknown().any(|unknown| unknown == id));
            let mut found: BTreeSet<_> = known.iter().map(|(id, ..)| id.clone()).collect();
            let mut moved = self.moved_agents(known).await;
            let pending = sql::query_as(ADVANCES).bind(owner).fetch_all(&mut *tx).await?;
            to_account(pending, &account).for_each(|session| moved.leave_open(session));
            found.retain(|session| !moved.unknown.contains(session));
            if found.is_empty() { return Ok(()); }
            let here: Vec<AgentRow> = sql::query_as(AGENTS_HERE).bind(owner).bind(account.as_str()).fetch_all(&mut *tx).await?;
            let mut agents = all_agents(here, &moved, &account)?;
            agents.retain(|(session, ..)| found.contains(session));
            plan.sessions.retain(|target| !found.contains(&target.session_id));
            plan.sessions.extend(session_targets(agents));
            plan.sort_sessions();
            sql::query("UPDATE provider_account_operations SET result=$3 WHERE owner_user_id=$1 AND operation_id=$2")
                .bind(owner).bind(operation).bind(serde_json::to_string(&receipt)?).execute(&mut *tx).await?;
            // Of the others the main Store can have old rows, and they are not asked for here.
            if let Some(plan) = &mut receipt.revocation { plan.sessions.retain(|target| found.contains(&target.session_id)); }
            $capture(&mut tx, owner, operation, &receipt, &moved).await?;
            sql::commit(tx).await?;
        }}; }
        match &self.backend {
            StorageBackend::Postgres(db) => find!(db, agent_stops::capture_retired_pg),
            StorageBackend::Sqlite(db) => find!(db, agent_stops::capture_retired_sqlite),
        }
        Ok(())
    }

    /// Why a session of the plan still has unknown agents. If its row is gone, nobody can
    /// say any more that its worker has ended, so this one stays until a person looks.
    pub(super) async fn why_agents_are_unknown(
        &self,
        session: &str,
        account: &ProviderAccountId,
    ) -> Result<&'static str> {
        macro_rules! read { ($db:expr) => {{
            let exists: bool = sql::query_scalar("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=$1)")
                .bind(session).fetch_one(&$db.pool).await?;
            let pending = sql::query_as("SELECT session_id,to_agent FROM session_agent_advances WHERE session_id=$1 AND phase NOT IN ('committed','aborted')")
                .bind(session).fetch_all(&$db.pool).await?;
            (exists, to_account(pending, account).next().is_some())
        }}; }
        let (exists, pending) = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        Ok(match (exists, pending) {
            (false, _) => "session_deleted_with_unknown_agents",
            (true, true) => "session_agent_change_pending",
            (true, false) => "session_agents_unreadable",
        })
    }
}
