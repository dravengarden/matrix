//! Decisions over a single session snapshot. No timers, writes or worker calls.
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use cowboy::session_binding::{Binding, Change, Login, Release, Target};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Action, ActorCall, Now, State, Step, View, Worker};
use crate::{
    core::{ProviderUpdateOffer, Status as Shown},
    matrix_session_rules::{
        Rules, Status, release,
        reload::{Phase, Rollback},
        session::{Command, Context, Facts, Input, Session},
        stop,
    },
    server::session_provider_updates::{newer, offer_auto_schedule},
};

#[derive(Serialize, Deserialize)]
struct Pending {
    #[serde(flatten)]
    record: Rollback<Value>,
    owner: u64,
    part: u64,
    epoch: String,
    machine: String,
    agent: i64,
    login: Option<i64>,
    answer: Option<Answer>,
    halted: bool,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Answer {
    Refused,
    MayHaveStopped,
}

pub(super) struct Plan {
    pub next: Binding,
    pub lifecycle: Option<Command>,
    pub stop: Option<Stop>,
}

pub(super) struct Stop {
    pub command: String,
    pub operation: String,
    pub epoch: String,
}

impl Plan {
    fn pin(next: Binding) -> Self {
        Self {
            next,
            lifecycle: None,
            stop: None,
        }
    }
}

fn target(release: &Release) -> Result<Target<'_>> {
    let version = release.version.as_deref().context("missing version")?;
    let digest = release.digest.as_deref().context("missing digest")?;
    ensure!(!version.is_empty() && !digest.is_empty(), "unknown release");
    Ok(Target { version, digest })
}

pub(super) fn lifecycle(state: &State, command: Command, now: Now) -> Result<State> {
    let facts = Facts {
        open: false,
        unread: true,
        context: Context::Held { except: None },
        known: Vec::new(),
    };
    let out =
        Session::decide(state, Input { command, facts }, now).map_err(super::super::Refused)?;
    ensure!(
        out.effects.is_empty() && out.events.is_empty(),
        "worker change has other work"
    );
    Ok(out.state)
}

impl View {
    pub(in crate::server::session_actor) fn pending(&self) -> bool {
        self.stored.binding.reload_rollback.is_some()
    }

    fn eligible(&self, state: &State) -> bool {
        !self.providers.is_empty()
            && self.providers.iter().all(|p| p == "codex")
            && !self.machine.is_empty()
            && self.part > 0
            && self.stored.revision >= 0
            && !state.identity.managed
            && !state.trash.closing
            && !state.trash.moving
            && state.trash.trashed.is_none()
            && state.clear.is_none()
            && !state.moving
            && !state.fork_staging
            && state.reserved_by.is_none()
    }

    fn installed(&self) -> Result<&Release> {
        let candidate = self.candidate.as_ref().context("no admitted candidate")?;
        let login = self.stored.binding.auth_generation;
        let carried = login.is_some() && candidate.carried_login == login;
        release::admit_change(self.named, true, carried).map_err(anyhow::Error::msg)?;
        ensure!(
            candidate
                .release
                .behavior
                .as_ref()
                .is_some_and(|b| !b.is_null()),
            "no launch behavior"
        );
        Ok(&candidate.release)
    }

    /// A read-only projection. No automatic policy is enabled on this lane.
    #[must_use]
    pub fn offer(&self, state: &State) -> Option<ProviderUpdateOffer> {
        if !self.eligible(state)
            || self.pending()
            || !self.portable
            || state.stop_asked
            || matches!(self.worker, Worker::Unavailable)
        {
            return None;
        }
        let status = match state.status {
            Status::Running => Shown::Running,
            Status::Busy => Shown::Busy,
            Status::Exited => Shown::Exited,
            Status::Crashed => Shown::Crashed,
            Status::Interrupted => Shown::Interrupted,
            Status::Starting => return None,
        };
        let binding = &self.stored.binding;
        let current = target(&binding.release).ok()?;
        let next = target(self.installed().ok()?).ok()?;
        if !newer(current.version, next.version) {
            return None;
        }
        let when_idle = binding.update_when_idle == Some(Value::Bool(true));
        let (automatic_after, on_open) = offer_auto_schedule(
            status,
            false,
            false,
            false,
            false,
            matches!(self.worker, Worker::Idle { .. }),
            None,
            Duration::ZERO,
            Duration::ZERO,
            false,
        );
        Some(ProviderUpdateOffer {
            version: next.version.into(),
            digest: next.digest.into(),
            when_idle,
            automatic_after,
            on_open,
        })
    }

    fn idle(&self, expected: Target<'_>) -> Result<&str> {
        let Worker::Idle {
            epoch,
            version,
            digest,
        } = &self.worker
        else {
            anyhow::bail!("worker not idle");
        };
        ensure!(
            !epoch.is_empty() && version == expected.version && digest == expected.digest,
            "worker does not match the release"
        );
        Ok(epoch)
    }

    fn begin(
        &self,
        state: &State,
        generation: u64,
        operation: &str,
        reload: bool,
        version: &str,
        digest: &str,
    ) -> Result<Plan> {
        ensure!(
            !self.pending() && !state.stop_asked && !state.stop.failed,
            "session held"
        );
        let binding = &self.stored.binding;
        let from = target(&binding.release)?;
        let candidate = self.installed()?;
        let to = target(candidate)?;
        let holder = release::Holder {
            status: state.status,
            in_flight: !state.flight.free() || state.sent.is_some(),
            managed: state.identity.managed,
            unchanged: to.version == version && to.digest == digest,
            portable: self.portable,
        };
        ensure!(
            from.version != version || from.digest != digest,
            "already pinned"
        );
        let rollback = if reload {
            release::admit_reload(holder, false, false).map_err(anyhow::Error::msg)?;
            ensure!(state.status == Status::Running, "no running worker");
            let record = Rollback {
                operation_id: operation.into(),
                version: from.version.into(),
                digest: from.digest.into(),
                behavior: binding.release.behavior.clone(),
                target_version: version.into(),
                target_digest: digest.into(),
                phase: Phase::BeforeStopAttempt,
                stop_command_id: None,
            };
            Some(serde_json::to_value(Pending {
                record,
                owner: generation,
                part: self.part,
                epoch: self.idle(from)?.into(),
                machine: self.machine.clone(),
                agent: binding.agent_no,
                login: binding.auth_generation,
                answer: None,
                halted: false,
            })?)
        } else {
            release::admit_repin(holder, None).map_err(anyhow::Error::msg)?;
            ensure!(self.worker == Worker::Absent, "worker still present");
            None
        };
        let change = Change::Reload {
            release: candidate.clone(),
            login: Login::Generation(binding.auth_generation),
            rollback,
        };
        let next = binding.changed(change).context("login changed")?;
        let mut plan = Plan::pin(next);
        plan.lifecycle = reload.then_some(Command::Reloading);
        Ok(plan)
    }

    fn read_back(&self, generation: u64) -> Result<Pending> {
        let binding = &self.stored.binding;
        let raw = binding
            .reload_rollback
            .as_ref()
            .context("no pending reload")?;
        let pending: Pending = serde_json::from_value(raw.clone())?;
        let pin = target(&binding.release)?;
        let stored = pending.record.stored(pin.version, pin.digest, Some(raw));
        ensure!(
            stored.same_operation
                && stored.at_target
                && pending.owner == generation
                && pending.part == self.part
                && pending.machine == self.machine
                && pending.agent == binding.agent_no
                && pending.login == binding.auth_generation,
            "reload no longer owns this binding"
        );
        Ok(pending)
    }

    pub(super) fn halt(&self, generation: u64) -> Result<Binding> {
        let mut pending = self.read_back(generation)?;
        pending.halted = true;
        let mut next = self.stored.binding.clone();
        next.reload_rollback = Some(serde_json::to_value(pending)?);
        Ok(next)
    }

    /// Check again immediately before dispatch under the session gate.
    /// The ledger's one-shot permission is separately required.
    pub fn may_stop(&self, generation: u64, command: &str) -> bool {
        let Ok(pending) = self.read_back(generation) else {
            return false;
        };
        let record = &pending.record;
        let old = Target {
            version: &record.version,
            digest: &record.digest,
        };
        !pending.halted
            && pending.answer.is_none()
            && record.phase == Phase::StopAttempted
            && record.stop_command_id.as_deref() == Some(command)
            && self.idle(old).is_ok_and(|epoch| epoch == pending.epoch)
            && !self.providers.is_empty()
            && self.providers.iter().all(|p| p == "codex")
    }

    pub(super) fn decide(
        &self,
        state: &State,
        step: Step,
        generation: u64,
        call: ActorCall<'_>,
    ) -> Result<Option<Plan>> {
        ensure!(
            self.eligible(state),
            "session not eligible for release changes"
        );
        let binding = &self.stored.binding;
        let request = match step {
            Step::Request(request) => request,
            Step::Answer { effect, refused } => {
                if !self.pending() {
                    return Ok(None);
                }
                let mut pending = self.read_back(generation)?;
                if pending.record.stop_command_id.as_deref() != Some(&effect)
                    || pending.answer.is_some()
                {
                    return Ok(None);
                }
                pending.answer = Some(if refused {
                    Answer::Refused
                } else {
                    Answer::MayHaveStopped
                });
                let mut next = binding.clone();
                next.reload_rollback = Some(serde_json::to_value(pending)?);
                return Ok(Some(Plan::pin(next)));
            }
        };
        ensure!(
            request.generation == generation
                && request.part == self.part
                && request.revision == self.stored.revision,
            "stale release request"
        );
        ensure!(
            state.flight.free() && state.sent.is_none() && !state.has_leases(),
            "work in progress"
        );
        let session = super::session(call.actor)?;
        let key = format!(
            "session/{session}/reload/{generation}/{}/{}",
            self.part, request.revision
        );
        let plan = match request.action {
            Action::Pin { version, digest } => {
                self.begin(state, generation, &key, false, &version, &digest)?
            }
            Action::Reload { version, digest } => {
                self.begin(state, generation, &key, true, &version, &digest)?
            }
            Action::Attempt { operation } => {
                ensure!(
                    state.status == Status::Starting && !state.stop_asked && !state.stop.failed,
                    "reload stopped"
                );
                let mut pending = self.read_back(generation)?;
                let old = pending.previous(&operation)?;
                ensure!(
                    !pending.halted && self.idle(old)? == pending.epoch,
                    "worker changed or reload stopped"
                );
                let command = format!("{operation}/stop");
                pending.record = pending
                    .record
                    .with_stop(&command)
                    .context("stop already attempted")?;
                let next = binding
                    .changed(Change::StopAttempted {
                        operation: &operation,
                        target: target(&binding.release)?,
                        rollback: serde_json::to_value(&pending)?,
                    })
                    .context("another reload")?;
                Plan {
                    next,
                    lifecycle: None,
                    stop: Some(Stop {
                        command,
                        operation,
                        epoch: pending.epoch,
                    }),
                }
            }
            Action::Undo { operation } => {
                let pending = self.read_back(generation)?;
                let old = pending.previous(&operation)?;
                ensure!(self.idle(old)? == pending.epoch, "old worker lost");
                let record = &pending.record;
                let refused = record
                    .stop_command_id
                    .as_deref()
                    .filter(|_| pending.answer == Some(Answer::Refused));
                ensure!(
                    record.allows_rollback(refused),
                    "stop may have reached worker"
                );
                let prior = Release {
                    version: Some(record.version.clone()),
                    digest: Some(record.digest.clone()),
                    behavior: record.behavior.clone(),
                };
                let next = binding
                    .changed(Change::Undo {
                        release: prior,
                        target: target(&binding.release)?,
                        login: Login::Generation(pending.login),
                    })
                    .context("cannot undo reload")?;
                running(next)
            }
            Action::Accept { operation } => {
                let pending = self.read_back(generation)?;
                pending.previous(&operation)?;
                ensure!(
                    pending.answer == Some(Answer::MayHaveStopped)
                        && self.idle(target(&binding.release)?)? != pending.epoch,
                    "no replacement observed"
                );
                let mut next = binding.clone();
                next.reload_rollback = None;
                running(next)
            }
        };
        Ok(Some(plan))
    }
}

impl Pending {
    fn previous(&self, operation: &str) -> Result<Target<'_>> {
        ensure!(self.record.operation_id == operation, "another reload");
        Ok(Target {
            version: &self.record.version,
            digest: &self.record.digest,
        })
    }
}

fn running(next: Binding) -> Plan {
    let command = Command::StatusChanged {
        to: Status::Running,
        reason: stop::Reason::Other,
        by_restart: false,
    };
    Plan {
        next,
        lifecycle: Some(command),
        stop: None,
    }
}
