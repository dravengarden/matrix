//! Diagnostic evidence inventory, never completion or dispatch authority.
use super::{LocalWipe, grant_admission, grants};
use crate::store::{Store, provider_accounts::Receipt};
use anyhow::{Context as _, Result, ensure};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Readiness {
    pub account_completed: bool,
    pub missing: Vec<Missing>,
    /// Public lifecycle entry remains gated; completion uses a locked writer.
    pub completion_admission: &'static str,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Missing {
    pub kind: &'static str,
    pub target: String,
}

impl Store {
    async fn subagents_missing(&self, account: &str) -> Vec<Missing> {
        let subagents = self.active_or_unconfirmed_subagents_for_account(account);
        match subagents.await {
            Ok(subagents) => subagents
                .into_iter()
                .map(|one| Missing {
                    kind: "subagent_end",
                    target: one.subagent_id,
                })
                .collect(),
            Err(error) => {
                tracing::warn!(%error, "the subagents of an account are unknown");
                vec![Missing {
                    kind: "subagents_unreadable",
                    target: account.to_owned(),
                }]
            }
        }
    }

    /// Read immutable plan locators and durable historical evidence. Concurrent
    /// progress may make this inventory conservative; it never authorizes work.
    pub async fn provider_revocation_readiness(
        &self,
        owner: &str,
        operation: &str,
    ) -> Result<Readiness> {
        let receipt = self
            .provider_account_receipt(owner, operation)
            .await?
            .context("revocation_operation_missing")?;
        let plan = receipt
            .revocation
            .as_ref()
            .context("revocation_plan_missing")?;
        let mut missing = Vec::new();
        for session in plan.agents_unknown() {
            missing.push(Missing {
                kind: self
                    .why_agents_are_unknown(session, &receipt.account_id)
                    .await?,
                target: session.to_owned(),
            });
        }
        for target in plan.sessions.iter().filter(|target| !target.is_unknown()) {
            missing.extend(agent_session_missing(self, owner, operation, &receipt, target).await?);
        }
        for target in &plan.logins {
            let login = self
                .provider_login_receipt(owner, &target.operation_id)
                .await?
                .context("login_operation_missing")?;
            missing.extend(login_missing(&receipt, target, &login, operation));
        }
        for target in &plan.grants {
            let grant = self
                .provider_grant_receipt(owner, &target.operation_id)
                .await?
                .context("grant_operation_missing")?;
            ensure!(
                grant.account_id == receipt.account_id
                    && grant.machine_id == target.machine_id
                    && grant.operation_id == target.operation_id,
                "grant_scope_mismatch"
            );
            missing.extend(grant_missing(&receipt, &grant));
        }
        missing.extend(self.subagents_missing(receipt.account_id.as_str()).await);
        if !plan.browsers.is_empty() {
            let busy = self.busy_machines(owner, operation, &receipt).await?;
            append_browser_missing(&receipt, plan, &busy, &mut missing);
        }
        missing.extend(
            super::account_removals::missing(&receipt)
                .into_iter()
                .map(|target| Missing {
                    kind: "account_removal",
                    target,
                }),
        );
        missing.extend(
            super::super::portable::missing(&receipt)
                .into_iter()
                .map(|(kind, target)| Missing { kind, target }),
        );
        Ok(Readiness {
            account_completed: receipt.revocation_completed,
            missing,
            completion_admission: "internal_only",
        })
    }
}

fn login_missing(
    receipt: &Receipt,
    target: &super::OperationTarget,
    login: &crate::store::provider_accounts::logins::Receipt,
    operation: &str,
) -> Vec<Missing> {
    let mut missing = Vec::new();
    let cleanup_valid =
        grant_admission::validate_login_cleanup(receipt, target, login, operation).is_ok();
    if !cleanup_valid {
        missing.push(Missing {
            kind: "login_cleanup",
            target: target.operation_id.clone(),
        });
    }
    // A leader-exit receipt and native logout command success do not
    // cover descendants. Never silently upgrade those existing proofs.
    let never_spawned = cleanup_valid
        && (login.never_dispatched()
            || receipt
                .login_stops
                .get(&target.operation_id)
                .is_some_and(|e| {
                    !e.observation.process_started
                        && !e.observation.leader_exited
                        && e.observation.candidate_removed
                }));
    let native_trees_exited = cleanup_valid
        && login
            .native_logout
            .as_ref()
            .is_some_and(|e| e.observation.process_trees_exited);
    let portable_tree_exited = cleanup_valid
        && receipt
            .login_stops
            .get(&target.operation_id)
            .is_some_and(|e| e.observation.process_tree_exited && e.observation.leader_exited);
    if !never_spawned && !native_trees_exited && !portable_tree_exited {
        missing.push(Missing {
            kind: "login_process_tree_exit",
            target: target.operation_id.clone(),
        });
    }
    missing
}

pub(super) async fn agent_session_missing(
    store: &Store,
    owner: &str,
    operation: &str,
    receipt: &Receipt,
    target: &super::SessionTarget,
) -> Result<Vec<Missing>> {
    ensure!(
        !target.agent_nos.is_empty() && target.agent_nos.iter().all(|n| *n > 0),
        "invalid revocation agent scope"
    );
    let mut missing = Vec::new();
    let stopped = store
        .provider_account_stop(owner, operation, &target.session_id)
        .await?;
    for agent in &target.agent_nos {
        let evidence = store
            .provider_account_agent_stop(
                owner,
                operation,
                &crate::session_agent_key::SessionAgentKey::new(&target.session_id, *agent),
            )
            .await?;
        missing.extend(agent_missing(
            receipt,
            target,
            *agent,
            evidence.as_ref(),
            stopped.as_ref(),
        ));
    }

    Ok(missing)
}

/// What is missing until this agent has ended. The stop of the whole session is of the agent
/// that was noted last, and counts only for agent 1: an older release noted only that.
pub(super) fn agent_missing(
    receipt: &Receipt,
    target: &super::SessionTarget,
    agent: u32,
    evidence: Option<&super::agent_stops::AgentStop>,
    session: Option<&super::stops::Evidence>,
) -> Vec<Missing> {
    use super::agent_stops::{AgentStop, current_evidence};
    let session = session.filter(|_| agent == 1);
    let stopped = match evidence {
        Some(evidence) if evidence.retired() => return Vec::new(),
        Some(AgentStop::Retired { .. }) => None,
        Some(AgentStop::Current { evidence }) => Some(current_evidence(evidence, session)),
        None => session,
    };
    session_missing(receipt, target, agent, stopped)
}

#[cfg(test)]
mod tests;

pub(super) fn grant_missing(receipt: &Receipt, grant: &grants::Receipt) -> Vec<Missing> {
    let local = match (&grant.phase, receipt.local_wipes.get(&grant.operation_id)) {
        (grants::Phase::Cancelled, Some(LocalWipe::CancelledDiscarded)) => true,
        (grants::Phase::Committed { generation }, Some(LocalWipe::Wiped { generation: wiped })) => {
            grant.expected_generation.checked_add(1) == Some(*generation)
                && wiped > generation
                && *wiped < u64::MAX
        }
        _ => false,
    };
    let mut missing = Vec::new();
    if !local {
        missing.push(Missing {
            kind: "local_grant_wipe",
            target: grant.operation_id.clone(),
        });
    }
    match grant.phase {
        grants::Phase::Prepared => missing.push(Missing {
            kind: "grant_cancellation",
            target: grant.operation_id.clone(),
        }),
        grants::Phase::Cancelled => (), // Never admitted for delivery.
        grants::Phase::Committed { generation } => {
            let remote = receipt
                .remote_wipes
                .get(&grant.operation_id)
                .is_some_and(|e| {
                    e.grant_operation == grant.operation_id
                        && e.machine_id == grant.machine_id
                        && e.recipient_fingerprint == grant.recipient_fingerprint
                        && e.generation > generation
                        && e.generation < u64::MAX
                        && grant.expected_generation.checked_add(1) == Some(generation)
                });
            if !remote {
                missing.push(Missing {
                    kind: "remote_grant_wipe",
                    target: grant.operation_id.clone(),
                });
            }
        }
    }
    missing
}

fn session_missing(
    receipt: &Receipt,
    target: &super::SessionTarget,
    agent: u32,
    stopped: Option<&super::stops::Evidence>,
) -> Vec<Missing> {
    let mut missing = Vec::new();
    let scoped_stop = stopped.as_ref().is_some_and(|e| {
        e.account_id == receipt.account_id
            && e.session_id == target.session_id
            && target.machine_id.as_ref() == Some(&e.machine_id)
    });
    if !scoped_stop {
        missing.push(Missing {
            kind: "session_stop",
            target: target.session_id.clone(),
        });
    }
    // Existing acknowledgements share one format across systemd and
    // Direct mode. Direct mode observes only the owned leader, so this
    // historical receipt cannot certify descendant termination.
    if !scoped_stop
        || !stopped
            .as_ref()
            .and_then(|e| e.tree_exit.as_ref())
            .is_some_and(|tree| {
                tree.request.account_id == receipt.account_id
                    && tree.request.session_id == target.session_id
                    && tree.request.agent_no.unwrap_or(1) == agent
                    && !tree.launch_id.is_nil()
            })
    {
        missing.push(Missing {
            kind: "session_process_tree_exit",
            target: target.session_id.clone(),
        });
    }
    missing
}

fn append_browser_missing(
    receipt: &Receipt,
    plan: &super::Plan,
    busy: &super::busy_machines::BusyMachines,
    missing: &mut Vec<Missing>,
) {
    for target in &plan.browsers {
        if !receipt.browser_revocations.contains_key(&target.machine_id) {
            missing.push(Missing {
                kind: busy
                    .reason(&target.machine_id)
                    .unwrap_or("browser_revocation"),
                target: target.machine_id.clone(),
            });
        }
    }
}
