//! A Machine that gets another credential from the vault replaces its idle
//! workers by itself, once each, and says so before the old one ends. To the
//! service that is a planned end: the next prompt starts the session again.
//! The replacement has no start of the service. It is put to sleep first.
//! So is a worker that reports again after its run was closed, because nobody
//! could reach it for a minute or a person ended it. It gets no message, and
//! the next start waits until it is gone: never two agents for a session.
use super::*;

const PREFIX: &str = "roll:";

#[derive(Default)]
pub(super) struct Rolls(BTreeMap<String, Roll>);

struct Roll {
    epoch: String,
    /// The Machine was told to put it to sleep.
    asked: bool,
    /// Its run is over, and so is the turn it may still be in.
    closed: bool,
}

impl Rolls {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
    pub(super) fn is(&self, session: &str, epoch: &str) -> bool {
        self.0.get(session).is_some_and(|r| r.epoch == epoch)
    }
}

impl<L: Ledger> Inner<L> {
    /// The worker of `v` ends now because its Machine replaces it.
    pub(super) fn planned(&self, v: &crate::View) -> bool {
        v.turn.is_none()
            && self.ledger.one_sign_in(
                &v.binding.launch.provider,
                &v.binding.launch.provider_account_id,
            )
            && self
                .workers
                .get(&v.binding.launch.session_id)
                .is_some_and(|w| w.drain_requested && v.accepts(w))
    }

    fn replaces(&self, v: &crate::View, w: &WorkerSnapshot) -> Result<bool, Error> {
        let id = &w.session_id;
        if self.rolls.is(id, &w.worker_epoch) {
            return Ok(true);
        }
        if w.worker_epoch.is_empty()
            || !wire::live(w)
            || !self.ledger.one_sign_in(
                &v.binding.launch.provider,
                &v.binding.launch.provider_account_id,
            )
        {
            return Ok(false);
        }
        let mut next = w.clone();
        if let Some(launch) = &mut next.launch {
            // It continues the thread, which the first start did not know.
            if launch.agent_session_id.is_some() && launch.agent_session_id != v.native {
                return Ok(false);
            }
            launch
                .agent_session_id
                .clone_from(&v.binding.launch.agent_session_id);
        }
        if !v.matches_launch(&next) {
            return Ok(false);
        }
        Ok(match &v.binding.worker {
            Some(old) => *old != w.worker_epoch,
            // The next start is recorded, and waits until this one is gone.
            None => {
                v.previous_worker.is_some()
                    && self
                        .ledger
                        .start_for(&v.binding)?
                        .is_none_or(|r| matches!(r.outcome, Outcome::NotWritten(_)))
            }
        })
    }

    /// Whether `w` is such a replacement. Then it is dealt with.
    pub(super) fn rolled(
        &mut self,
        v: &crate::View,
        w: &WorkerSnapshot,
        closed: bool,
    ) -> Result<bool, Error> {
        if !closed && !self.replaces(v, w)? {
            return Ok(false);
        }
        let id = w.session_id.clone();
        if !wire::live(w) {
            self.rolls.0.remove(&id);
            self.retire(&id);
            self.ledger.rolled(v, None)?;
            return Ok(true);
        }
        if v.binding.worker.is_some() && !v.exited {
            // The line was down when the old one ended.
            self.ledger.rolled(v, None)?;
        }
        if self.workers.get(&id).is_some_and(|old| {
            old.worker_epoch == w.worker_epoch && old.last_runtime_seq > w.last_runtime_seq
        }) {
            return Ok(true);
        }
        self.invalidate(&id);
        self.workers.insert(id.clone(), w.clone());
        if !self.rolls.is(&id, &w.worker_epoch) {
            let roll = Roll {
                epoch: w.worker_epoch.clone(),
                asked: false,
                closed,
            };
            self.rolls.0.insert(id.clone(), roll);
        }
        self.sleep_replacement(&id)?;
        Ok(true)
    }

    fn sleep_replacement(&mut self, id: &str) -> Result<(), Error> {
        let Some(roll) = self.rolls.0.get_mut(id).filter(|r| !r.asked) else {
            return Ok(());
        };
        let epoch = &roll.epoch;
        let Some(w) = self.workers.get(id).filter(|w| w.worker_epoch == *epoch) else {
            return Ok(());
        };
        if let Some(turn) = w.current_turn_id.as_ref().filter(|_| roll.closed) {
            // It names this turn of this worker, so a repeat meets nothing else.
            let command = machine_wire::CoreCommand::CancelTurn {
                session_id: id.to_owned(),
                command_id: format!("{PREFIX}{epoch}"),
                cmid: turn.clone(),
                target: machine_wire::DeliveryTarget {
                    worker_epoch: epoch.clone(),
                    turn_id: turn.clone(),
                },
            };
            return self.send(wire::runtime(Frame::CoreCommand { command }));
        }
        if !idle(w) {
            return Ok(());
        }
        roll.asked = true;
        let command = machine_wire::CoreCommand::HibernateSession {
            ended_questions: None,
            session_id: id.to_owned(),
            command_id: format!("{PREFIX}{epoch}"),
            expected_worker_epoch: Some(epoch.clone()),
        };
        self.send(wire::runtime(Frame::CoreCommand { command }))
    }

    // A Running snapshot can precede release of the Machine's launch fence.
    // After a refusal an idle worker may never send another snapshot. The
    // Machine rechecks the epoch and idleness under its reservation lock.
    pub(super) fn retry_rolls(&mut self) -> Result<(), Error> {
        let waiting: Vec<_> = self
            .rolls
            .0
            .iter()
            .filter(|(_, r)| !r.asked)
            .map(|(id, _)| id.clone())
            .collect();
        for id in waiting {
            self.sleep_replacement(&id)?;
        }
        Ok(())
    }

    pub(super) fn roll_answer(&mut self, session: &str, command: &str, accepted: bool) -> bool {
        let Some(epoch) = command.strip_prefix(PREFIX) else {
            return false;
        };
        if !accepted && let Some(roll) = self.rolls.0.get_mut(session) {
            roll.asked &= roll.epoch != epoch;
        }
        true
    }

    /// Events of such a worker can change whether it may sleep now, never the
    /// transcript.
    pub(super) fn roll_event(
        &mut self,
        session: &str,
        epoch: &str,
        agent_no: Option<u32>,
        seq: u64,
        event: &machine_wire::RuntimeEvent,
    ) {
        if self.rolls.is(session, epoch)
            && let Some(w) = self.workers.get_mut(session)
            && w.worker_epoch == epoch
            && w.agent_no == agent_no
            && seq > w.last_runtime_seq
        {
            snapshot::observe(w, event);
            w.last_runtime_seq = seq;
        }
    }

    pub(super) fn observe_roll(&mut self, frame: &Frame) {
        if let Frame::WorkerEvent {
            session_id,
            worker_epoch,
            agent_no,
            runtime_seq,
            event,
            ..
        } = frame
        {
            self.roll_event(session_id, worker_epoch, *agent_no, *runtime_seq, event);
        }
    }
}
