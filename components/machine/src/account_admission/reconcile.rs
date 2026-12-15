//! Exit evidence belongs to an exact recorded lifetime; a returned future,
//! disconnected IPC peer, or stop acknowledgement is not evidence.

use super::*;
use std::time::Duration;

pub const WORKER_DISPATCH_ENV: &str = "COWBOY_SERIALIZED_WORKER_LAUNCH";

impl Admissions {
    pub(super) fn release_unstarted(
        &self,
        key: &str,
        fence: u64,
        operation: &str,
        abandon_replacement: bool,
    ) -> Result<()> {
        let gate = self.gate(key);
        let state = gate.state.lock();
        if let Some(mut record) = self.record(key)?
            && record.fence == fence
            && record.operation_id == operation
        {
            if record.replacing && abandon_replacement {
                record.replacing = false;
                self.persist(key, &record)?;
            }
            // A replacement fence revoked its predecessor, but abandoning the
            // proposal is not proof that the predecessor's dispatch task has
            // finished. In particular, don't erase its still-Reserved holder.
            let predecessor_active = state
                .active
                .iter()
                .any(|(prior, activity)| *prior != fence && !*activity.done.borrow());
            if record.state == AdmissionState::Reserved
                && !record.replacing
                && record.unbound()
                && record.helper_units.is_empty()
                && !predecessor_active
            {
                self.remove(key)?;
            }
        }
        Ok(())
    }

    pub(super) fn release(&self, key: &str, expected: &Reservation) -> Result<()> {
        let gate = self.gate(key);
        let _guard = gate.state.lock();
        if let Some(current) = self.record(key)?
            && current.same_lifetime(expected)
        {
            self.remove(key)?;
        }
        Ok(())
    }

    /// Active dispatch owners are not reclaimed by the background observer:
    /// a multi-stage reset can be between two contained processes.
    pub async fn reconcile(&self, providers: &impl ExitEvidence) -> Result<()> {
        let boot = crate::boot_identity::current()?;
        for key in self.keys()? {
            let record = {
                let gate = self.gate(&key);
                let state = gate.state.lock();
                let Some(record) = self.record(&key)? else {
                    continue;
                };
                if boot.is_some_and(|boot| boot != record.boot_id) {
                    self.remove(&key)?;
                    continue;
                }
                if state.active.iter().any(|(_, a)| !*a.done.borrow()) {
                    continue;
                }
                record
            };
            // Take an exclusive stopping fence for orphaned finite operations.
            // In particular, a stale reconciler must not clear a *successor's*
            // per-account usage-unit journal after an explicit stop releases
            // the old holder. The stop ticket owns the record until proof ends.
            if record.holder_kind != HolderKind::Worker {
                if let Ok(ticket) = self.begin_stop(&record.holder()) {
                    let _ = ticket.finish(providers).await;
                }
                continue;
            }
            // A worker can survive its broker. Passive reconciliation does
            // not acquire permission to kill that worker.
            if prove_exit(providers, &record, false).await.is_ok()
                && settle_worker_journal(providers, &record).await.is_ok()
            {
                self.release(&key, &record)?;
            }
        }
        Ok(())
    }
}

impl Lease {
    fn snapshot(&self) -> Result<Reservation> {
        let gate = self.0.admissions.gate(&self.0.key);
        let _state = gate.state.lock();
        self.current_locked()
    }

    /// End a finite invocation or a worker reaper. A revoked fence cannot
    /// release a successor. Unknown exit leaves the bound record on disk.
    pub async fn finish(&self, providers: &impl ExitEvidence) -> Result<()> {
        let record = self.snapshot()?;
        ensure!(
            !record.replacing,
            "replacement predecessor exit unconfirmed"
        );
        self.confirm_and_release(providers, &record).await
    }

    /// The final dispatch owner has returned. An abandoned cutover can be
    /// settled passively too, but an unbound predecessor still executing its
    /// revoked dispatch task keeps the reservation occupied.
    pub(super) async fn finish_worker_lifetime(&self, providers: &impl ExitEvidence) -> Result<()> {
        let record = {
            let gate = self.0.admissions.gate(&self.0.key);
            let state = gate.state.lock();
            let record = self.current_locked()?;
            ensure!(
                record.holder_kind == HolderKind::Worker,
                "worker admission scope changed"
            );
            ensure!(
                !record.unbound()
                    || !state.active.iter().any(|(fence, activity)| {
                        *fence != record.fence && !*activity.done.borrow()
                    }),
                "worker predecessor dispatch is still active"
            );
            record
        };
        self.confirm_and_release(providers, &record).await
    }

    async fn confirm_and_release(
        &self,
        providers: &impl ExitEvidence,
        record: &Reservation,
    ) -> Result<()> {
        prove_exit(providers, record, record.holder_kind != HolderKind::Worker).await?;
        if record.holder_kind == HolderKind::Worker {
            settle_worker_journal(providers, record).await?;
        }
        self.0.admissions.release(&self.0.key, record)
    }

    /// Finish one reset stage before admitting the next (or hand off an
    /// already stopped worker). The same reservation stays occupied.
    pub async fn advance(&self, providers: &impl ExitEvidence) -> Result<()> {
        let record = self.snapshot()?;
        prove_exit(providers, &record, record.holder_kind != HolderKind::Worker).await?;
        if record.holder_kind == HolderKind::Worker {
            settle_worker_journal(providers, &record).await?;
        }
        let gate = self.0.admissions.gate(&self.0.key);
        let _dispatch = gate.dispatch.lock();
        let _state = gate.state.lock();
        let mut current = self.current_locked()?;
        ensure!(current.same_lifetime(&record), "account admission advanced");
        *self.0.group.lock() = None;
        current.containment = None;
        current.systemd_unit = None;
        current.helper_units.clear();
        current.systemd_cgroup = None;
        current.launch_id = None;
        current.dispatch_id = None;
        current.state = AdmissionState::Reserved;
        current.replacing = false;
        self.0.admissions.persist(&self.0.key, &current)
    }
}

pub(super) async fn prove_exit(
    providers: &impl ExitEvidence,
    record: &Reservation,
    stop: bool,
) -> Result<()> {
    ensure!(
        record.boot_id != uuid::Uuid::nil(),
        "invalid admission boot identity"
    );
    if crate::boot_identity::current()?.is_some_and(|boot| boot != record.boot_id) {
        return Ok(());
    }
    // A reserved record with no binding could not dispatch: binding is
    // persisted and fsynced before every synchronous spawn.
    if record.unbound() && record.helper_units.is_empty() {
        ensure!(
            record.state != AdmissionState::Spawned,
            "missing dispatch identity"
        );
        return Ok(());
    }
    if let Some(containment) = record.containment.as_ref() {
        if stop {
            containment.terminate().await?;
        } else {
            containment.confirm_empty()?;
        }
    } else {
        ensure!(
            record.unbound() && record.state != AdmissionState::Spawned,
            "account process ownership unconfirmed"
        );
    }
    // The client tree has stopped submitting jobs. Verify every named
    // service and its pinned cgroup before ownership can be released.
    for (unit, cgroup) in &record.helper_units {
        providers.confirm_unit(unit, Some(cgroup), stop).await?;
    }
    if let Some(unit) = &record.systemd_unit {
        if record.holder_kind == HolderKind::Worker {
            confirm_worker_unit(record, unit, stop).await?;
        } else {
            providers
                .confirm_unit(unit, record.systemd_cgroup.as_deref(), stop)
                .await?;
            if record.holder_kind == HolderKind::Usage && unit.starts_with("cowboy-usage-") {
                providers
                    .reconcile_usage(&record.account.account_id)
                    .await?;
            }
        }
    }
    Ok(())
}

/// The worker's stable unit name is not an incarnation. Pin its expected
/// cgroup before dispatch and add a unique marker to the actual unit.
pub async fn worker_unit_cgroup(providers: &impl ExitEvidence, unit: &str) -> Result<String> {
    let app = providers
        .expected_unit_cgroup("cowboy-auth-admission-probe.service")
        .await?
        .context("user unit cgroup unavailable")?;
    let root = Path::new(&app)
        .parent()
        .and_then(Path::parent)
        .context("user slice missing")?;
    let path = root
        .join("cowboy.slice")
        .join("cowboy-agents.slice")
        .join(unit);
    Ok(path
        .to_str()
        .context("worker cgroup path invalid")?
        .to_owned())
}

async fn observe_unit(unit: &str) -> Result<std::collections::BTreeMap<String, String>> {
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::process::Command::new("systemctl")
            .kill_on_drop(true)
            .args([
                "--user",
                "show",
                unit,
                "--property=Id,LoadState,ActiveState,Job,ControlGroup,Environment,InvocationID",
            ])
            .output(),
    )
    .await??;
    ensure!(output.status.success(), "worker unit observation failed");
    let mut fields = std::collections::BTreeMap::new();
    for line in String::from_utf8(output.stdout)?.lines() {
        let (name, value) = line.split_once('=').context("invalid unit observation")?;
        ensure!(
            fields.insert(name.to_owned(), value.to_owned()).is_none(),
            "duplicate unit observation"
        );
    }
    ensure!(
        fields.get("Id").is_some_and(|id| id == unit),
        "unit identity changed"
    );
    Ok(fields)
}

fn unit_matches(
    record: &Reservation,
    fields: &std::collections::BTreeMap<String, String>,
) -> Result<()> {
    let value = |key: &str| {
        fields
            .get(key)
            .map(String::as_str)
            .context("missing unit observation")
    };
    let marker = format!(
        "{WORKER_DISPATCH_ENV}={}",
        record
            .dispatch_id
            .context("worker dispatch identity unavailable")?
    );
    let cgroup = value("ControlGroup")?;
    ensure!(
        cgroup.is_empty() || Some(cgroup) == record.systemd_cgroup.as_deref(),
        "worker cgroup changed"
    );
    match value("LoadState")? {
        "not-found" => ensure!(
            value("ActiveState")? == "inactive"
                && value("Job")?.is_empty()
                && value("InvocationID")?.is_empty()
                && value("Environment")?.is_empty()
                && cgroup.is_empty(),
            "worker unit absence unconfirmed"
        ),
        "loaded" => ensure!(
            shell_words::split(value("Environment")?)?.contains(&marker),
            "worker unit invocation changed"
        ),
        _ => anyhow::bail!("worker unit state unavailable"),
    }
    Ok(())
}

async fn confirm_worker_unit(record: &Reservation, unit: &str, stop: bool) -> Result<()> {
    let initial = observe_unit(unit).await?;
    unit_matches(record, &initial)?;
    if stop && initial["LoadState"] != "not-found" {
        let _ = tokio::time::timeout(
            Duration::from_secs(30),
            tokio::process::Command::new("systemctl")
                .kill_on_drop(true)
                .args(["--user", "stop", unit])
                .status(),
        )
        .await;
    }
    let check = |fields: &std::collections::BTreeMap<String, String>| -> Result<()> {
        unit_matches(record, fields)?;
        ensure!(
            matches!(
                fields.get("ActiveState").map(String::as_str),
                Some("inactive" | "failed")
            ) && fields.get("Job").is_some_and(String::is_empty),
            "worker unit still active"
        );
        Ok(())
    };
    check(&observe_unit(unit).await?)?;
    let path = Path::new(
        record
            .systemd_cgroup
            .as_deref()
            .context("worker cgroup missing")?,
    );
    ensure!(
        path.is_absolute()
            && path.file_name().and_then(|n| n.to_str()) == Some(unit)
            && path
                .components()
                .skip(1)
                .all(|c| matches!(c, std::path::Component::Normal(_))),
        "invalid worker cgroup scope"
    );
    let root = Path::new(crate::cgroup::CGROUP_ROOT);
    ensure!(
        root.join("cgroup.controllers").is_file(),
        "cgroup v2 unavailable"
    );
    match std::fs::read_to_string(root.join(path.strip_prefix("/")?).join("cgroup.events")) {
        Ok(events) => ensure!(
            events
                .lines()
                .filter_map(|line| line.strip_prefix("populated "))
                .collect::<Vec<_>>()
                == ["0"],
            "worker tree still populated"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            ensure!(
                matches!(std::fs::symlink_metadata(root.join(path.strip_prefix("/")?)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound),
                "worker tree observation unavailable"
            );
        }
        Err(error) => return Err(error.into()),
    }
    check(&observe_unit(unit).await?)
}

pub(super) async fn settle_worker_journal(
    providers: &impl ExitEvidence,
    record: &Reservation,
) -> Result<()> {
    if let Some(key) = record.session_key() {
        providers
            .settle_worker_exit(WorkerEvidence {
                key: &key,
                account: &record.account,
                launch_id: record.launch_id,
                containment: record.containment.as_ref(),
                systemd: record.systemd_unit.is_some(),
            })
            .await?;
    }
    Ok(())
}

impl Lease {
    pub async fn stop_predecessor(&self, providers: &impl ExitEvidence) -> Result<()> {
        let record = self.snapshot()?;
        if record.replacing {
            self.replacement_effected();
            prove_exit(providers, &record, true).await?;
            settle_worker_journal(providers, &record).await?;
        }
        Ok(())
    }
}

impl Lease {
    /// A proposed rollout was refused before sending Stop. Keep the worker's
    /// exact holder, but don't strand its account behind a proposed handoff.
    pub fn abandon_replacement(&self) -> Result<()> {
        let gate = self.0.admissions.gate(&self.0.key);
        let _state = gate.state.lock();
        let mut record = self.current_locked()?;
        if record.replacing {
            record.replacing = false;
            self.0.admissions.persist(&self.0.key, &record)?;
        }
        Ok(())
    }
}
