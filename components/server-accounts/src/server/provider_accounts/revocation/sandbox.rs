//! Removal of a revoked named-only account's sandbox on every Machine that
//! may hold it (`store::provider_accounts::revocation::account_removals`).
//! Runs only once every planned session is stopped and every native profile
//! is cleaned up; completion waits for every Machine's receipt.
use crate::store::{
    Store,
    provider_accounts::revocation::account_removals::{
        self, Evidence, RemoveObservation, RemoveRequest,
    },
};
use anyhow::{Context as _, Result};
use serde::Serialize;
use std::sync::Arc;

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Removed,
    /// Offline, no reply yet, or a Machine that cannot remove accounts yet.
    Pending,
    /// The daemon answered without confirming both removals.
    Unconfirmed,
}

#[derive(Debug, Serialize)]
pub struct Target {
    machine: String,
    state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

/// One Machine's destructive `remove_account`, for the Controller.
pub trait Remover: Send + Sync {
    /// Whether `machine` is connected; the closure checks it is still the
    /// same connection when the receipt is recorded.
    fn connection(&self, machine: &str) -> Option<Box<dyn Fn() -> bool + Send + Sync>>;
    /// The fingerprint of `machine`'s current enrollment.
    fn enrollment(&self, machine: &str) -> futures::future::BoxFuture<'static, Option<String>>;
    fn remove(
        &self,
        machine: &str,
        request: &RemoveRequest,
    ) -> futures::future::BoxFuture<'static, Result<RemoveObservation, String>>;
}

/// The production [`Remover`]: the Machine's account-sandbox daemon
/// `remove_account` (`MachineCommand::AccountSandboxRemove`, answered only by
/// `MachineEvent::AccountSandboxRemoveObserved` for the same request). A
/// Machine below protocol 48, offline or refusing keeps the removal pending.
pub struct MachineRemover(pub Arc<super::super::super::AppState>);

impl Remover for MachineRemover {
    fn connection(&self, machine: &str) -> Option<Box<dyn Fn() -> bool + Send + Sync>> {
        let (connection, _) = self.0.machine_control.connection_protocol(machine)?;
        let state = Arc::clone(&self.0);
        Some(Box::new(move || {
            state.machine_control.is_current(&connection)
        }))
    }

    fn enrollment(&self, machine: &str) -> futures::future::BoxFuture<'static, Option<String>> {
        let (state, machine) = (Arc::clone(&self.0), machine.to_owned());
        Box::pin(async move {
            let key = state
                .store
                .as_ref()?
                .machine_encryption_public_key(&machine)
                .await
                .ok()??;
            Some(crate::admin::hex_sha256(key.as_bytes()))
        })
    }

    fn remove(
        &self,
        machine: &str,
        request: &RemoveRequest,
    ) -> futures::future::BoxFuture<'static, Result<RemoveObservation, String>> {
        let (state, machine, request) = (Arc::clone(&self.0), machine.to_owned(), request.clone());
        Box::pin(async move {
            state
                .machine_control
                .account_sandbox_remove(&machine, &request)
                .await
        })
    }
}

pub async fn run(
    store: &Store,
    remover: &dyn Remover,
    owner: &str,
    operation: &str,
) -> Result<Vec<Target>> {
    let receipt = store
        .provider_account_receipt(owner, operation)
        .await?
        .context("revocation_operation_missing")?;
    let plan = receipt.revocation.as_ref();
    let unknown = plan.is_some_and(|plan| !plan.agents_unknown.is_empty());
    let mut targets = Vec::new();
    for machine in account_removals::required_machines(&receipt) {
        // One of them can still run there.
        if unknown {
            targets.push(Target {
                machine,
                state: State::Pending,
                detail: Some("session_agents_unknown".into()),
            });
            continue;
        }
        if receipt.account_removals.contains_key(&machine) {
            targets.push(Target {
                machine,
                state: State::Removed,
                detail: None,
            });
            continue;
        }
        let request = account_removals::request(&receipt, operation, &machine)
            .context("account_removal_scope_mismatch")?;
        let (dispatched, never_dispatched) =
            dispatch_enrollments(store, owner, &receipt, &machine).await?;
        let (state, detail) = if never_dispatched {
            // No planned sign-in reached the Machine: nothing exists there.
            record_absent(store, owner, operation, &machine, &request).await
        } else {
            remove_one(
                store,
                remover,
                (owner, operation, &machine),
                &request,
                &dispatched,
            )
            .await
        };
        targets.push(Target {
            machine,
            state,
            detail,
        });
    }
    Ok(targets)
}

/// The enrollments that dispatched a planned sign-in of the account on
/// `machine`, and whether every planned sign-in there was refused before
/// enqueue (a proven `never_dispatched`; an unknown outcome is not).
async fn dispatch_enrollments(
    store: &Store,
    owner: &str,
    receipt: &crate::store::provider_accounts::Receipt,
    machine: &str,
) -> Result<(std::collections::BTreeSet<String>, bool)> {
    let mut dispatched = std::collections::BTreeSet::new();
    let mut never = true;
    for target in receipt
        .revocation
        .iter()
        .flat_map(|plan| &plan.logins)
        .filter(|target| target.machine_id == machine)
    {
        match store
            .provider_login_receipt(owner, &target.operation_id)
            .await?
        {
            Some(login) => {
                never &= login.never_dispatched();
                dispatched.extend(login.dispatch_recipient_fingerprint);
            }
            None => never = false,
        }
    }
    Ok((dispatched, never))
}

/// Record that nothing of the account exists on `machine` (no planned
/// sign-in was ever dispatched there); the store re-verifies it.
async fn record_absent(
    store: &Store,
    owner: &str,
    operation: &str,
    machine: &str,
    request: &RemoveRequest,
) -> (State, Option<String>) {
    let evidence = Evidence {
        machine_id: machine.to_owned(),
        observation: RemoveObservation {
            request: request.clone(),
            home_removed: true,
            user_removed: true,
        },
        observed_at_ms: crate::usage::now_ms(),
        recipient_fingerprint: None,
    };
    match store
        .record_provider_account_removal(owner, operation, &evidence, || true)
        .await
    {
        Ok(_) => (State::Removed, None),
        Err(error) => (State::Pending, Some(error.to_string())),
    }
}

async fn remove_one(
    store: &Store,
    remover: &dyn Remover,
    (owner, operation, machine): (&str, &str, &str),
    request: &RemoveRequest,
    dispatched: &std::collections::BTreeSet<String>,
) -> (State, Option<String>) {
    let Some(current) = remover.connection(machine) else {
        return (State::Pending, Some("machine_offline".into()));
    };
    let Some(enrollment) = remover.enrollment(machine).await else {
        return (State::Pending, Some("machine_unavailable".into()));
    };
    // The destructive request goes only to an enrollment that dispatched a
    // planned sign-in there; the receipt writer verifies it again.
    if !dispatched.contains(&enrollment) || !current() {
        return (State::Pending, Some("machine_enrollment_changed".into()));
    }
    let observation = match tokio::time::timeout(
        std::time::Duration::from_secs(20),
        remover.remove(machine, request),
    )
    .await
    {
        Ok(Ok(observation)) => observation,
        Ok(Err(detail)) => return (State::Pending, Some(detail)),
        Err(_) => return (State::Pending, Some("timeout".into())),
    };
    if observation.request != *request || !(observation.home_removed && observation.user_removed) {
        return (
            State::Unconfirmed,
            Some("account_removal_unconfirmed".into()),
        );
    }
    let evidence = Evidence {
        machine_id: machine.to_owned(),
        observation,
        observed_at_ms: crate::usage::now_ms(),
        recipient_fingerprint: Some(enrollment),
    };
    match store
        .record_provider_account_removal(owner, operation, &evidence, current)
        .await
    {
        Ok(_) => (State::Removed, None),
        Err(error) => (State::Pending, Some(error.to_string())),
    }
}

#[cfg(test)]
mod tests;
