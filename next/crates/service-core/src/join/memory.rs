//! Resolve both enrollment and live request authority from the ledger.
//! A disable takes effect immediately. Enabling needs a fresh worker descriptor.
use super::*;
use machine_wire::{MemoryIdentity, SessionExtensions};
use rusqlite::Transaction;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
pub(crate) struct Memory {
    pub installed: AtomicBool,
    failures: Mutex<std::collections::BTreeSet<String>>,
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
        if self.memory.is_none()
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
            // An exited worker still has a durable Machine binding. Native
            // Google profiles read the latest credentials in the same home,
            // but changing the binding number is refused as adoption.
            if let Some(kept) = self.kept_login(tx, s, &reg)? {
                launch.provider_auth_generation = Some(kept);
            } else if let Some(home) =
                self.google_home(&reg.digest, launch.provider_auth_generation)
            {
                launch.provider_auth_generation = Some(home);
            }
            launch.delegation_launch = reg.delegation.and_then(|d| d.launch);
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

#[cfg(test)]
#[test]
fn native_google_wake_keeps_the_machine_binding_after_two_logins_and_sharing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let launch = machine_wire::StartSession {
        session_id: "n-old".into(),
        provider: "antigravity".into(),
        provider_version: "1".into(),
        provider_generation_digest: "digest".into(),
        generation: "worker".into(),
        provider_auth_generation: Some(1),
        agent_session_id: Some("old-thread".into()),
        ..Default::default()
    };
    let mut view = machine_link::View::new(machine_link::Session {
        account: "fixture".into(),
        epoch: 1,
        worker: Some("previous".into()),
        launch: launch.clone(),
    })
    .unwrap();
    view.exited = true;
    db.write_with(|tx| {
        tx.execute_batch(include_str!("../host/login/schema.sql"))?;
        let reg = serde_json::json!({"owner":{"Person":"reader"},"provider":"antigravity","digest":"digest","creation":"one"});
        tx.execute("INSERT INTO service_sessions VALUES('n-old',?)", [serde_json::to_vec(&reg)?])?;
        tx.execute("INSERT INTO link_views VALUES('n-old',?)", [serde_json::to_vec(&view)?])?;
        for number in [1, 2] {
            tx.execute(
                "INSERT INTO native_logins VALUES('fixture',?,?,'{}','owner',0,'completed',?)",
                (format!("native-{number}"), number, "a".repeat(64)),
            )?;
        }
        Ok(())
    })?;
    let native = Joined::new(db.clone(), Arc::default(), "fixture".into())
        .with_provider_kinds([("digest".into(), ProviderKind::Antigravity)])
        .with_vault(false)?
        .with_login_generation(|| Some(2));
    let mut local = launch.clone();
    local.provider_auth_generation = Some(2);
    native.launch_settings("n-old", &mut local)?;
    assert_eq!(local.provider_auth_generation, Some(1));
    assert_eq!(native.first_for("n-old", 2)?, 1);
    let service = Joined::new(db, Arc::default(), "fixture".into())
        .with_provider_kinds([("digest".into(), ProviderKind::Antigravity)])
        .with_vault(true)?
        .with_first_login(|| Some(2))
        .with_login_generation(|| Some(3));
    let mut wake = launch;
    wake.provider_auth_generation = Some(3);
    service.launch_settings("n-old", &mut wake)?;
    assert_eq!(wake.provider_auth_generation, Some(1));
    assert_eq!(wake.agent_session_id.as_deref(), Some("old-thread"));

    // A rejected replacement already overwrote the current number. Only
    // the specific previous, exited worker can attest the original one.
    let mut failed = view.clone();
    failed.binding.worker = None;
    failed.binding.epoch = 2;
    failed.previous_worker = Some("previous".into());
    failed.binding.launch.provider_auth_generation = Some(2);
    failed.start_failure = Some((
        "attempt".into(),
        "session subscription cannot change through worker adoption".into(),
    ));
    native.db.write_with(|tx| {
        tx.execute(
            "UPDATE link_views SET body=?",
            [serde_json::to_vec(&failed)?],
        )?;
        tx.execute(
            "INSERT INTO service_past_workers VALUES('n-old','previous',?)",
            [serde_json::to_vec(&view)?],
        )?;
        Ok(())
    })?;
    for route in [&native, &service] {
        wake.provider_auth_generation = Some(3);
        route.launch_settings("n-old", &mut wake)?;
        assert_eq!(wake.provider_auth_generation, Some(1));
    }
    // End anyway seals an unbound attempt under a synthetic worker ID.
    // A later Resume must still see the last *real* worker.
    failed.binding.worker = Some(failed.end_epoch());
    failed.start_failure = None;
    native.db.write_with(|tx| {
        tx.execute(
            "UPDATE link_views SET body=?",
            [serde_json::to_vec(&failed)?],
        )?;
        Ok(())
    })?;
    native.launch_settings("n-old", &mut wake)?;
    assert_eq!(wake.provider_auth_generation, Some(2));
    native.db.write_with(|tx| {
        tx.execute(
            "INSERT INTO service_forced_ends VALUES('n-old','unbound-start-2',2,'choice')",
            [],
        )?;
        Ok(())
    })?;
    native.launch_settings("n-old", &mut wake)?;
    assert_eq!(wake.provider_auth_generation, Some(1));
    for bad in 0..5 {
        let mut prior = view.clone();
        match bad {
            0 => prior.binding.account = "other".into(),
            1 => prior.exited = false,
            2 => prior.binding.launch.provider_auth_generation = Some(3),
            3 => prior.binding.worker = Some("wrong".into()),
            _ => prior.binding.launch.session_id = "other".into(),
        }
        native.db.write_with(|tx| {
            tx.execute(
                "UPDATE service_past_workers SET body=?",
                [serde_json::to_vec(&prior)?],
            )?;
            Ok(())
        })?;
        native.launch_settings("n-old", &mut wake)?;
        assert_eq!(wake.provider_auth_generation, Some(2));
    }
    // Settings return grants no access to a shared session via the
    // persistent home. Native and shared numbers may be interleaved.
    native.db.write_with(|tx| {
        tx.execute("INSERT INTO native_logins VALUES('fixture','native:machine:control-back-fixture',5,'{}','owner',0,'failed',NULL)", [])?;
        tx.execute("INSERT INTO native_logins VALUES('fixture','new',6,'{}','owner',0,'completed',?)", ["a".repeat(64)])?;
        Ok(())
    })?;
    assert_eq!(native.first_for("n-old", 6)?, 2);
    assert_eq!(native.first_for("n-old", 5)?, 5);
    failed.binding.launch.provider_auth_generation = Some(3);
    native.db.write_with(|tx| {
        tx.execute(
            "UPDATE link_views SET body=?",
            [serde_json::to_vec(&failed)?],
        )?;
        Ok(())
    })?;
    assert_eq!(native.first_for("n-old", 6)?, 6);
    assert!(native.launch_settings("n-old", &mut wake).is_err());
    let reg = native
        .db
        .read_with(|tx| Joined::registration_in(tx, "n-old"))?
        .unwrap();
    assert!(native.login_block("n-old", &reg)?.is_some());
    Ok(())
}
