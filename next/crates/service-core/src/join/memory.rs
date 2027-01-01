//! Resolve both enrollment and live request authority from the ledger.
//! A disable takes effect immediately. Enabling needs a fresh worker descriptor.
use super::*;
use machine_wire::{MemoryIdentity, SessionExtensions};
use rusqlite::Transaction;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

pub(crate) struct Memory {
    /// The backend keeps the memory of this one person. Another person here
    /// gets none until the identity names the person.
    owner: String,
    pub installed: AtomicBool,
    failures: Mutex<std::collections::BTreeSet<String>>,
}

impl Memory {
    pub(crate) fn of(owner: String) -> Self {
        Self {
            owner,
            installed: AtomicBool::default(),
            failures: Mutex::default(),
        }
    }
}

impl Joined {
    pub(super) fn switches(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        reg: &Registration,
    ) -> Result<Option<SessionExtensions>> {
        let Principal::Person(owner) = &reg.owner else {
            return Ok(None);
        };
        if self.memory.as_ref().is_none_or(|m| m.owner != *owner)
            || reg.project().is_none()
            || !matches!(reg.provider.as_str(), "codex" | "antigravity")
            || reg.account().unwrap_or(&self.original) != self.scope
            || manage::resting(tx, s)?
        {
            return Ok(None);
        }
        let base = agent_defaults::read(tx, owner, &reg.provider)?;
        let rules = session_tools::stored(tx, s)?.and_then(|r| r.rules);
        let memory_tools = rules
            .as_ref()
            .and_then(|r| r.memory_tools)
            .or(base.memory_tools)
            .unwrap_or(false);
        let memory_recall = rules
            .as_ref()
            .and_then(|r| r.memory_recall)
            .or(base.memory_recall)
            .unwrap_or(false);
        Ok(
            (memory_tools || memory_recall).then_some(SessionExtensions {
                schema: 1,
                memory_tools,
                memory_recall,
            }),
        )
    }

    pub(crate) fn launch_settings(
        &self,
        s: &str,
        launch: &mut machine_wire::StartSession,
    ) -> Result<()> {
        self.db.read_with(|tx| {
            let reg = Self::registration_in(tx, s)?.context("unknown session")?;
            launch.extensions = self.switches(tx, s, &reg)?;
            if let Some(kept) = self.kept_login(tx, s, &reg)? {
                launch.provider_auth_generation = Some(kept);
            }
            launch.delegation_launch = reg.delegation.and_then(|d| d.launch);
            if let Some(home) = self.google_home(&reg.digest, launch.provider_auth_generation) {
                launch.provider_auth_generation = Some(home);
            }
            Ok(())
        })
    }

    pub(crate) fn memory_identity(
        &self,
        s: &str,
        machine: &str,
        recall: bool,
    ) -> Result<(MemoryIdentity, u64)> {
        ensure!(!self.db.needs_review(), "review required");
        self.db.read_with(|tx| {
            let reg = Self::registration_in(tx, s)?.context("unknown session")?;
            let permits = |x: &SessionExtensions| {
                x.schema == 1
                    && if recall {
                        x.memory_recall
                    } else {
                        x.memory_tools
                    }
            };
            ensure!(
                self.switches(tx, s, &reg)?.as_ref().is_some_and(permits),
                "disabled"
            );
            let view = machine::view(tx, s)?.context("no worker")?;
            let launch = &view.binding.launch;
            ensure!(
                !view.exited
                    && !view.worker_fault
                    && view.binding.account == self.scope
                    && launch.session_id == s
                    && launch.agent_no.unwrap_or(1) == 1
                    && launch.provider == reg.provider
                    && !launch.system
                    && launch.extensions.as_ref().is_some_and(permits),
                "not enrolled"
            );
            // The authenticated sender runs the worker. For a split launch the
            // project is on its execution Machine, which owns the workspace.
            use machine_wire::execution::LaunchBinding;
            let (environment, workspace) = match launch.execution_binding.as_deref() {
                Some(LaunchBinding::Split(binding)) => {
                    ensure!(
                        binding.validate().is_ok()
                            && binding.runtime.machine_id == machine
                            && binding.runtime.cwd == launch.cwd,
                        "wrong runtime"
                    );
                    (
                        binding.environment.machine_id.clone(),
                        binding.workspace.id.clone(),
                    )
                }
                Some(LaunchBinding::Image(_)) => anyhow::bail!("image child has no memory access"),
                Some(LaunchBinding::Colocated(binding)) => {
                    let p = &binding.pending;
                    ensure!(
                        p.machine_id == machine
                            && p.session_id == s
                            && p.account_id == launch.provider_account_id
                            && binding.matches(p, &launch.cwd),
                        "wrong checkout"
                    );
                    (p.machine_id.clone(), binding.workspace.id.clone())
                }
                None => (machine.into(), reg.project().context("no project")?.into()),
            };
            Ok((
                MemoryIdentity {
                    machine: environment,
                    session: s.into(),
                    workspace: Some(workspace),
                    provider: reg.provider,
                },
                view.binding.epoch,
            ))
        })
    }

    pub(crate) fn memory_result(&self, s: &str, ok: bool) {
        if let Some(m) = &self.memory {
            let changed = {
                let mut failures = m.failures.lock().unwrap();
                if ok {
                    failures.remove(s)
                } else {
                    failures.insert(s.into())
                }
            };
            if changed {
                self.changed(s)
            }
        }
    }

    pub(super) fn memory_notice(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        reg: &Registration,
    ) -> Result<Option<String>> {
        if let Some(m) = &self.memory
            && let Some(policy) = self.switches(tx, s, reg)?
        {
            if !m.installed.load(Ordering::Relaxed) || m.failures.lock().unwrap().contains(s) {
                return Ok(Some(
                    "Zion is unavailable. Work continues without shared memory.".into(),
                ));
            }
            if machine::view(tx, s)?.is_some_and(|v| {
                !v.exited
                    && v.binding.launch.extensions.as_ref().is_none_or(|x| {
                        (policy.memory_tools && !x.memory_tools)
                            || (policy.memory_recall && !x.memory_recall)
                    })
            }) {
                return Ok(Some(
                    "Reload the session to enable the new memory settings.".into(),
                ));
            }
        }
        Ok(None)
    }
}
