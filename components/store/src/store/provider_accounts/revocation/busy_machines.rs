//! Where something of a revoked account can still run. Its browser profile stays on such a
//! Machine until the end of that is confirmed, and is removed on all others at once.
use super::readiness::agent_session_missing;
use crate::store::{Store, provider_accounts::Receipt};
use anyhow::Result;
use std::collections::BTreeMap;

/// Each Machine with the reason why its profile stays.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct BusyMachines {
    machines: BTreeMap<String, &'static str>,
    /// Something can run on a Machine that nobody can name, so all of them wait.
    any: Option<&'static str>,
}

impl BusyMachines {
    #[must_use]
    pub fn reason(&self, machine: &str) -> Option<&'static str> {
        self.any.or_else(|| self.machines.get(machine).copied())
    }

    /// The subagents of the account cannot be read, so they can run anywhere.
    pub fn subagents_unknown(&mut self) {
        self.add(None, "browser_waits_for_unknown_subagents");
    }

    fn add(&mut self, machine: Option<&str>, reason: &'static str) {
        match machine {
            Some(machine) if !machine.is_empty() => {
                self.machines.entry(machine.to_owned()).or_insert(reason);
            }
            _ => self.any = self.any.or(Some(reason)),
        }
    }
}

impl Store {
    /// # Errors
    /// When the revocation or its stops cannot be read.
    pub async fn busy_machines(
        &self,
        owner: &str,
        operation: &str,
        receipt: &Receipt,
    ) -> Result<BusyMachines> {
        let mut busy = BusyMachines::default();
        let account = receipt.account_id.as_str();
        for target in receipt.revocation.iter().flat_map(|plan| &plan.sessions) {
            if target.is_unknown() {
                busy.add(None, "browser_waits_for_unknown_agents");
            } else if !agent_session_missing(self, owner, operation, receipt, target)
                .await?
                .is_empty()
            {
                let machine = target.machine_id.as_deref();
                busy.add(machine, "browser_waits_for_session_agent");
            }
        }
        let commands = self.active_or_unconfirmed_background_commands_for_account(account);
        match commands.await {
            Ok(commands) => {
                for command in &commands {
                    let machine = Some(command.target_machine_id.as_str());
                    busy.add(machine, "browser_waits_for_background_command");
                }
            }
            Err(error) => {
                tracing::warn!(%error, "the background commands of an account are unknown");
                busy.add(None, "browser_waits_for_unknown_commands");
            }
        }
        let subagents = self.active_or_unconfirmed_subagents_for_account(account);
        match subagents.await {
            Ok(subagents) => {
                for subagent in &subagents {
                    // Its worker and its tools can be on two Machines.
                    for machine in [&subagent.runtime_machine_id, &subagent.target_machine_id] {
                        busy.add(Some(machine), "browser_waits_for_subagent");
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "the subagents of an account are unknown");
                busy.subagents_unknown();
            }
        }
        Ok(busy)
    }
}
