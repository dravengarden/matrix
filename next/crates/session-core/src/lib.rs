//! Pure session proposals. Queue and flight rules adapted from
//! components/session-rules/src/session/sending.rs at
//! 68e580ad7ad79c634f211474a3e522253b27a265.
//! Text and durable attempt history stay with the caller.
mod generated;
use generated::{Action, Code, CoreCall, CoreReply, Cursor, Operation, Phase};

const MAX_QUEUE: usize = 128;
const MAX_COUNT: u64 = 9_007_199_254_740_991;

/// Decode one Session.CoreCall and return canonical Session.CoreReply bytes.
/// None means preserve the input and refuse the entire proposal.
#[must_use]
pub fn decide(input: &[u8]) -> Option<Vec<u8>> {
    if input.len() > 131_072 {
        return None;
    }
    let call: CoreCall = serde_json::from_slice(input).ok()?;
    if !call.state.valid() {
        return None;
    }
    let reply = call.apply();
    serde_json::to_vec(&reply).ok()
}

impl Cursor {
    fn valid(&self) -> bool {
        let active = self.attempt_id.is_some();
        let item = self.current.is_some();
        let shape = match self.phase {
            Phase::Cold | Phase::Ready => !active && !item,
            Phase::Starting => active && !item,
            Phase::Running | Phase::Writing => active && item,
            Phase::Uncertain => active,
        };
        shape
            && (self.stop_id.is_none() || (item && self.stop_id != self.attempt_id))
            && (self.missing_until == 0
                || (self.phase != Phase::Cold && self.missing_until > self.through))
            && self.queue.iter().enumerate().all(|(i, key)| {
                Some(key) != self.current.as_ref() && !self.queue[..i].contains(key)
            })
    }

    fn reply(self, code: Code) -> CoreReply {
        CoreReply {
            state: self,
            code,
            action: None,
        }
    }

    fn propose(self, action: Action) -> CoreReply {
        CoreReply {
            state: self,
            code: Code::Accepted,
            action: Some(action),
        }
    }

    fn drain(mut self, next: String) -> CoreReply {
        if self.phase != Phase::Ready
            || self.stopped
            || self.missing_until != 0
            || self.queue.is_empty()
        {
            return self.reply(Code::Accepted);
        }
        self.current = Some(self.queue.remove(0));
        self.attempt_id = Some(next);
        self.phase = Phase::Writing;
        self.propose(Action::WritePrompt)
    }

    fn close(&mut self, phase: Phase) {
        self.phase = phase;
        self.attempt_id = None;
        self.current = None;
        self.stop_id = None;
    }
}

impl CoreCall {
    fn apply(self) -> CoreReply {
        use Operation::*;
        let Self {
            state: mut s,
            step,
            next,
            admission,
        } = self;
        // The ledger also checks candidate IDs against all past attempts.
        if s.attempt_id.as_ref() == Some(&next) || s.stop_id.as_ref() == Some(&next) {
            return s.reply(Code::Stale);
        }
        match step.operation {
            Submit => {
                let Some(item) = step.item else {
                    return s.reply(Code::Stale);
                };
                if s.current.as_ref() == Some(&item) || s.queue.contains(&item) {
                    return s.reply(Code::Duplicate);
                }
                if s.queue.len() >= MAX_QUEUE {
                    return s.reply(Code::Limit);
                }
                s.queue.push(item);
                s.drain(next)
            }
            Start => {
                if s.phase != Phase::Cold {
                    return s.reply(Code::Busy);
                }
                if s.stopped {
                    return s.reply(Code::Stopped);
                }
                let Some(gate) = admission.filter(|a| !a.held) else {
                    return s.reply(Code::Held);
                };
                if !gate.spaced {
                    return s.reply(Code::Spacing);
                }
                if gate.brake {
                    return s.reply(Code::Brake);
                }
                if s.epoch == MAX_COUNT {
                    return s.reply(Code::Limit);
                }
                // Informational only. Account admission owns spacing and crash limits.
                s.starts = (s.starts + 1).min(MAX_COUNT);
                s.epoch += 1;
                // The transcript sequence belongs to the session across epochs.
                s.phase = Phase::Starting;
                s.attempt_id = Some(next);
                s.propose(Action::StartWorker)
            }
            Resume => {
                if s.stop_id.is_some() {
                    return s.reply(Code::Busy);
                }
                s.stopped = false;
                s.drain(next)
            }
            Stop => {
                // A queue hold can outlive a refused or deferred stop.
                if s.stop_id.is_some() && s.phase != Phase::Running {
                    return s.reply(Code::Duplicate);
                }
                s.stopped = true;
                if s.current.is_none() || s.missing_until != 0 {
                    return s.reply(Code::Accepted);
                }
                s.stop_id = Some(next);
                s.propose(Action::Stop)
            }
            Restart => s.reply(Code::Accepted),
            Written | NotWritten | Uncertain | Timeout => s.settle(step, next),
            Echo | Finished | Question | Exit => s.observe(step, next),
        }
    }
}

impl Cursor {
    fn settle(mut self, step: generated::Step, next: String) -> CoreReply {
        use Operation::*;
        let id = Some(&step.attempt_id);
        if self.stop_id.as_ref() == id {
            if matches!(step.operation, Written | NotWritten) {
                self.stop_id = None;
            }
            return self.reply(Code::Accepted);
        }
        if self.attempt_id.as_ref() != id || self.phase == Phase::Running {
            return self.reply(Code::Stale);
        }
        if self.missing_until != 0 {
            return self.reply(Code::Gap);
        }
        match step.operation {
            Timeout | Uncertain => self.phase = Phase::Uncertain,
            NotWritten => {
                if self.current.is_some() {
                    self.stopped = true;
                    self.close(Phase::Ready);
                } else {
                    self.close(Phase::Cold);
                }
            }
            Written if self.current.is_none() => {
                self.close(Phase::Ready);
                return self.drain(next);
            }
            Written => self.phase = Phase::Running,
            _ => return self.reply(Code::Stale),
        }
        self.reply(Code::Accepted)
    }

    fn observe(mut self, step: generated::Step, next: String) -> CoreReply {
        let Some(source) = step.source else {
            return self.reply(Code::Stale);
        };
        // The enclosing Pack matches source.session to its authenticated session.
        // Exit describes the worker itself, even before its first turn
        // or after its last one. All other events need the exact attempt.
        if self.phase == Phase::Cold || source.epoch != self.epoch {
            return self.reply(Code::Stale);
        }
        if step.operation != Operation::Exit
            && (self.current.is_none()
                || source.attempt_id.as_ref() != Some(&step.attempt_id)
                || self.attempt_id != source.attempt_id)
        {
            return self.reply(Code::Stale);
        }
        if source.sequence <= self.through {
            return self.reply(Code::Duplicate);
        }
        if source.sequence != self.through + 1 {
            self.missing_until = self.missing_until.max(source.sequence);
            return self.reply(Code::Gap);
        }
        if source.sequence < self.missing_until
            && matches!(step.operation, Operation::Exit | Operation::Finished)
        {
            // A terminal event cannot discard known later evidence.
            return self.reply(Code::Gap);
        }
        self.through = source.sequence;
        if self.through >= self.missing_until {
            self.missing_until = 0;
        }
        match step.operation {
            Operation::Exit => {
                self.close(Phase::Cold);
                self.stopped = true;
            }
            Operation::Finished => {
                self.close(Phase::Ready);
                return self.drain(next);
            }
            _ => self.phase = Phase::Running,
        }
        self.reply(Code::Accepted)
    }
}
