//! Record observations only. The caller supplies facts under the Machine and
//! session leases and rolls the transaction back on any error.
use super::{Result, Tx, ensure, invalid, merge_text, operation, params, registry};
use crate::store::provider_accounts::{
    Receipt, Registry,
    revocation::{agent_stops::AgentStop, stops::Evidence},
};
use anyhow::Context as _;
use rusqlite::OptionalExtension as _;

pub(super) struct Stop<'a> {
    pub owner: &'a str,
    pub operation: &'a str,
    pub session: &'a str,
    pub agent: u32,
}

pub(super) struct Current<'a> {
    pub machine: &'a str,
    pub recipient: &'a str,
    pub connected: bool,
    // None denotes a proven legacy session without agent rows. An unknown
    // binding supplies no Current at all.
    pub active: Option<(u32, &'a str)>,
}

impl Stop<'_> {
    fn prior(&self, tx: &Tx<'_>) -> Result<Option<String>> {
        Ok(tx
            .query_row(
                "SELECT value FROM core_account_registry_provider_account_agent_stops
            WHERE owner_user_id=? AND operation_id=? AND session_id=? AND agent_no=?",
                params![self.owner, self.operation, self.session, self.agent],
                |r| r.get(0),
            )
            .optional()?)
    }

    fn legacy(&self, tx: &Tx<'_>) -> Result<Option<String>> {
        Ok(tx
            .query_row(
                "SELECT value FROM core_account_registry_provider_account_stops
            WHERE owner_user_id=? AND operation_id=? AND session_id=?",
                [self.owner, self.operation, self.session],
                |r| r.get(0),
            )
            .optional()?)
    }

    fn verify(&self, tx: &Tx<'_>, account: &str) -> Result<(Vec<u32>, String)> {
        ensure!(
            self.agent > 0
                && self.agent < i32::MAX.cast_unsigned()
                && !self.session.is_empty()
                && !self.owner.is_empty()
                && !self.operation.is_empty(),
            "invalid stop scope"
        );
        let (_, raw) =
            operation(tx, self.owner, self.operation)?.context("missing stop operation")?;
        let receipt: Receipt =
            serde_json::from_str(&raw).map_err(|e| invalid("stop operation", &e))?;
        let plan = receipt.revocation.context("missing revocation")?;
        let mut matches = plan
            .sessions
            .into_iter()
            .filter(|s| s.session_id == self.session);
        let target = matches.next().context("missing stop target")?;
        ensure!(
            matches.next().is_none()
                && !receipt.account_id.is_default()
                && receipt.account_id.as_str() == account
                && target.agent_nos.contains(&self.agent)
                && !target.is_unknown(),
            "stop scope mismatch"
        );
        Ok((
            target.agent_nos,
            target.machine_id.context("unresolved stop Machine")?,
        ))
    }

    fn revoking(&self, tx: &Tx<'_>, account: &str) -> Result<()> {
        let (revision, raw) = registry(tx, self.owner)?.context("registry unavailable")?;
        let row: Registry = serde_json::from_str(&raw).map_err(|e| invalid("registry", &e))?;
        let mut matches = row.accounts.iter().filter(|a| a.id.as_str() == account);
        ensure!(
            row.revision == revision
                && matches.next().is_some_and(|a| a.revoking && !a.enabled)
                && matches.next().is_none(),
            "account not revoking"
        );
        Ok(())
    }

    pub(super) fn record(
        &self,
        tx: &Tx<'_>,
        incoming: &Evidence,
        current: Option<&Current<'_>>,
    ) -> Result<()> {
        let account = incoming.account_id.as_str();
        let (agents, machine) = self.verify(tx, account)?;
        ensure!(
            self.session == incoming.session_id
                && machine == incoming.machine_id
                && !machine.is_empty()
                && !incoming.recipient_fingerprint.is_empty(),
            "stop scope mismatch"
        );
        if let Some(tree) = &incoming.tree_exit {
            incoming.require_tree_exit()?;
            ensure!(
                tree.request.agent_no.unwrap_or(1) == self.agent,
                "wrong agent"
            );
        }
        let old = self.prior(tx)?;
        let legacy = self.legacy(tx)?;
        let mut prior = None;
        if let Some(raw) = &old {
            let stop: AgentStop =
                serde_json::from_str(raw).map_err(|e| invalid("agent stop", &e))?;
            let AgentStop::Current { evidence } = stop else {
                anyhow::bail!("agent already retired")
            };
            prior = Some(serde_json::to_string(&evidence)?);
        }
        if self.agent == 1
            && let Some(raw) = &legacy
        {
            let stop: Evidence =
                serde_json::from_str(raw).map_err(|e| invalid("session stop", &e))?;
            if stop
                .tree_exit
                .as_ref()
                .is_none_or(|t| t.request.agent_no.unwrap_or(1) == 1)
            {
                prior = Some(match prior {
                    Some(value) => merge_text("provider_account_stops", &value, raw)?,
                    None => raw.clone(),
                });
            }
        }
        let raw = serde_json::to_string(incoming)?;
        let merged = if let Some(previous) = &prior {
            merge_text("provider_account_stops", previous, &raw)?
        } else {
            ensure!(incoming.tree_exit.is_none(), "session stop unconfirmed");
            raw
        };
        let evidence: Evidence =
            serde_json::from_str(&merged).map_err(|e| invalid("session stop", &e))?;
        if let Some(tree) = &evidence.tree_exit {
            evidence.require_tree_exit()?;
            ensure!(
                tree.request.agent_no.unwrap_or(1) == self.agent,
                "wrong agent"
            );
        }
        if prior.as_ref() != Some(&merged) {
            self.revoking(tx, account)?;
            let facts = current.context("missing stop binding")?;
            ensure!(
                facts.connected
                    && facts.machine == machine
                    && facts.recipient == incoming.recipient_fingerprint
                    && match facts.active {
                        Some(binding) => binding == (self.agent, account),
                        None => agents == [1],
                    },
                "stop binding changed"
            );
        }
        let value = serde_json::to_string(&AgentStop::Current { evidence })?;
        self.save(tx, old.as_deref(), &value)?;
        self.aggregate(tx, &agents, legacy.as_deref(), incoming)
    }

    // The caller captures a retired agent under the session lease. An
    // aggregate is not itself a worker observation.
    pub(super) fn retired(
        &self,
        tx: &Tx<'_>,
        account: &crate::store::provider_accounts::ProviderAccountId,
        exit: serde_json::Value,
    ) -> Result<()> {
        let (agents, machine) = self.verify(tx, account.as_str())?;
        let proof = AgentStop::Retired { exit };
        ensure!(proof.retired(), "retirement incomplete");
        let old = self.prior(tx)?;
        let value = serde_json::to_string(&proof)?;
        if old.as_ref() != Some(&value) {
            self.revoking(tx, account.as_str())?;
        }
        let legacy = self.legacy(tx)?;
        self.save(tx, old.as_deref(), &value)?;
        if legacy.is_none() {
            let aggregate = Evidence {
                account_id: account.clone(),
                session_id: self.session.to_owned(),
                machine_id: machine,
                recipient_fingerprint: String::new(),
                tree_exit: None,
            };
            self.aggregate(tx, &agents, None, &aggregate)?;
        }
        Ok(())
    }

    fn save(&self, tx: &Tx<'_>, old: Option<&str>, value: &str) -> Result<()> {
        let next = match old {
            Some(raw) => merge_text("provider_account_agent_stops", raw, value)?,
            None => value.to_owned(),
        };
        if Some(next.as_str()) != old {
            tx.execute("INSERT INTO core_account_registry_provider_account_agent_stops
                (owner_user_id,operation_id,session_id,agent_no,value) VALUES(?,?,?,?,?)
                ON CONFLICT(owner_user_id,operation_id,session_id,agent_no) DO UPDATE SET value=excluded.value",
                params![self.owner,self.operation,self.session,self.agent,next])?;
        }
        Ok(())
    }

    fn aggregate(
        &self,
        tx: &Tx<'_>,
        agents: &[u32],
        old: Option<&str>,
        scope: &Evidence,
    ) -> Result<()> {
        // Use agent one's strongest observation regardless of arrival order.
        // A retirement alone never supplies a worker observation.
        let mut primary = None;
        for &agent in agents {
            let Some(raw) = (Stop { agent, ..*self }).prior(tx)? else {
                return Ok(());
            };
            let stop: AgentStop =
                serde_json::from_str(&raw).map_err(|e| invalid("agent stop", &e))?;
            if stop.retired() {
                continue;
            }
            let AgentStop::Current { evidence } = stop else {
                anyhow::bail!("retirement incomplete")
            };
            ensure!(
                evidence.account_id == scope.account_id
                    && evidence.machine_id == scope.machine_id
                    && evidence.session_id == self.session
                    && !evidence.recipient_fingerprint.is_empty(),
                "stop scope mismatch"
            );
            if let Some(tree) = &evidence.tree_exit {
                evidence.require_tree_exit()?;
                ensure!(tree.request.agent_no.unwrap_or(1) == agent, "wrong agent");
            }
            if agent == 1 {
                primary = Some(evidence);
            }
        }
        if old.is_some() && primary.is_none() {
            return Ok(());
        }
        let value = serde_json::to_string(primary.as_ref().unwrap_or(scope))?;
        let next = match old {
            Some(raw) => merge_text("provider_account_stops", raw, &value)?,
            None => value,
        };
        if Some(next.as_str()) != old {
            tx.execute("INSERT INTO core_account_registry_provider_account_stops
                (owner_user_id,operation_id,session_id,value) VALUES(?,?,?,?)
                ON CONFLICT(owner_user_id,operation_id,session_id) DO UPDATE SET value=excluded.value",
                params![self.owner,self.operation,self.session,next])?;
        }
        Ok(())
    }
}
