//! An answer identifies one operation. Only the latest committed snapshot
//! supplies the view, including after a lost reply or a refusal.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Payload {
    Reload(Release, Login, Option<Value>),
    Stop(String, String, String, Value),
    Undo(Release, String, String, Login),
    Native(Option<String>),
    Clear(Value),
}

impl From<&Change<'_>> for Payload {
    fn from(change: &Change<'_>) -> Self {
        match change {
            Change::Reload {
                release,
                login,
                rollback,
            } => Self::Reload(release.clone(), *login, rollback.clone()),
            Change::StopAttempted {
                operation,
                target,
                rollback,
            } => Self::Stop(
                (*operation).to_owned(),
                target.version.into(),
                target.digest.into(),
                rollback.clone(),
            ),
            Change::Undo {
                release,
                target,
                login,
            } => Self::Undo(
                release.clone(),
                target.version.into(),
                target.digest.into(),
                *login,
            ),
            Change::Native(id) => Self::Native(id.clone()),
            Change::Clear { discarded } => Self::Clear(discarded.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Receipt {
    read: i64,
    payload: Payload,
    outcome: Operated,
    prior: Release,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Answer {
    pub id: String,
    pub outcome: Operated,
    pub duplicate: bool,
}

fn target_matches(record: &Value, operation: &str, target: Target<'_>) -> bool {
    !operation.is_empty()
        && record["operation_id"] == operation
        && record["target_version"] == target.version
        && record["target_digest"] == target.digest
}

impl Snapshot {
    fn permits(&self, gate: &Gate, op: &Operation<'_>) -> bool {
        let b = &self.stored.binding;
        match &op.change {
            Change::Reload {
                login,
                release,
                rollback,
            } => {
                *login == gate.login
                    && rollback.as_ref().is_none_or(|record| {
                        let (Some(version), Some(digest)) = (&release.version, &release.digest)
                        else {
                            return false;
                        };
                        target_matches(record, op.id, Target { version, digest })
                            && record["phase"] == "before_stop_attempt"
                    })
            }
            Change::StopAttempted {
                operation,
                target,
                rollback,
            } => {
                let Some(previous) = &b.reload_rollback else {
                    return false;
                };
                target_matches(previous, operation, *target)
                    && target_matches(rollback, operation, *target)
                    && rollback["phase"] == "stop_attempted"
                    && rollback["stop_command_id"]
                        .as_str()
                        .is_some_and(|id| !id.is_empty())
                    && previous["phase"] != "stop_attempted"
                    && may_stop(previous, operation, *target, rollback)
            }
            Change::Undo {
                release,
                login,
                target,
            } => {
                let Some(record) = &b.reload_rollback else {
                    return false;
                };
                let Some(id) = record["operation_id"].as_str() else {
                    return false;
                };
                *login == gate.login && target_matches(record, id, *target)
                    && b.release.is(*target)
                    && self.history.get(id).is_some_and(|receipt| {
                        receipt.prior == *release
                            && matches!(&receipt.payload, Payload::Reload(r, expected, _) if r.is(*target) && expected == login)
                            && matches!(receipt.outcome, Operated::Done(_))
                    })
            }
            Change::Clear { discarded } => {
                let Some(ids) = discarded.as_array() else {
                    return false;
                };
                let kept = |id: &str| ids.iter().any(|known| known == id);
                ids.iter().all(Value::is_string)
                    && b.native_id.as_deref().is_none_or(kept)
                    && b.cleared_natives.as_ref().is_none_or(|prior| {
                        prior
                            .as_array()
                            .is_some_and(|old| old.iter().all(|id| ids.contains(id)))
                    })
            }
            Change::Native(_) => true,
        }
    }

    fn apply(&mut self, op: &Operation<'_>, now: i64) -> Operated {
        if self.stored.revision == i64::MAX {
            return Operated::Refused;
        }
        let next = match self.stored.operation(op.read, op.change.clone()) {
            Outcome::Stale => return Operated::Stale,
            Outcome::Refused => return Operated::Refused,
            Outcome::Changed(next) => next,
        };
        if matches!(op.change, Change::Clear { .. } | Change::Native(_))
            && !self.track(next.binding.native_id.as_deref(), now)
        {
            return Operated::Fenced(Fence::Discarded);
        }
        if matches!(op.change, Change::Clear { .. }) {
            for native in self.natives.values_mut() {
                native.released_at_ms = Some(now);
                native.cleared_at_ms = Some(now);
            }
            for (epoch, state) in self.workers.iter() {
                if matches!(state, Epoch::Current | Epoch::Outdated)
                    && let Some(start) = self.starts.get_mut(epoch)
                {
                    start.changed_at_ms = now;
                }
            }
            self.workers.clear();
        }
        self.stored = (*next).clone();
        self.refresh();
        self.last = Some(op.id.to_owned());
        Operated::Done(next)
    }

    // The caller must atomically commit the receipt and proposed state.
    // A duplicate answers from the receipt even when the login has moved on.
    pub(super) fn propose(
        &self,
        gate: &Gate,
        op: &Operation<'_>,
        now: i64,
    ) -> Result<(Self, Answer), Fence> {
        if self.identity != gate.identity || op.id.is_empty() {
            return Err(Fence::Moved);
        }
        let payload = Payload::from(&op.change);
        if let Some(receipt) = self.history.get(op.id) {
            if receipt.read != op.read || receipt.payload != payload {
                return Err(Fence::Moved);
            }
            return Ok((
                self.clone(),
                Answer {
                    id: op.id.into(),
                    outcome: receipt.outcome.clone(),
                    duplicate: true,
                },
            ));
        }
        let mut next = self.clone();
        let outcome = if !gate.admits(self) {
            Operated::Fenced(Fence::Moved)
        } else if op.read != self.stored.revision {
            Operated::Stale
        } else if !self.permits(gate, op) {
            Operated::Refused
        } else {
            next.apply(op, now)
        };
        if !matches!(outcome, Operated::Done(_)) {
            next = self.clone();
        }
        next.history.insert(
            op.id.into(),
            Receipt {
                read: op.read,
                payload,
                outcome: outcome.clone(),
                prior: self.stored.binding.release.clone(),
            },
        );
        Ok((
            next,
            Answer {
                id: op.id.into(),
                outcome,
                duplicate: false,
            },
        ))
    }

    pub(super) fn reconcile(&self, answer: &Answer) -> Option<&Stored> {
        let receipt = self.history.get(&answer.id)?;
        if receipt.outcome != answer.outcome {
            return None;
        }
        if let Some(last) = &self.last {
            let Operated::Done(committed) = &self.history.get(last)?.outcome else {
                return None;
            };
            if committed.revision > self.stored.revision
                || (committed.revision == self.stored.revision && **committed != self.stored)
            {
                return None;
            }
        }
        Some(&self.stored)
    }
}
