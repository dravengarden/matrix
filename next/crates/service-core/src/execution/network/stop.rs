//! What a person can end while a part is away: the commands of a session, and
//! the workspace of a deleted session.
//!
//! A Stop or an End is a wish in the ledger. This is the only place that
//! carries it out, and it goes on until the Machine with the files confirms
//! that the command is gone. It never starts anything.
use super::*;
use std::hash::{BuildHasher, RandomState};

/// A start that is found nowhere for this long never arrived.
const ABSENT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Terminate,
    /// Only this proves the end. An answer to the one above does not.
    Read,
    /// The process is unknown. Did its start arrive at all?
    Started,
}

/// One command on its way to its end. The wish itself is in the ledger.
pub(super) struct Ending {
    process: String,
    service: String,
    binding: BindingV1,
    line: Option<Line>,
    step: Step,
    asked: Option<(String, Instant)>,
    next: Instant,
    rounds: u32,
    started: bool,
    absent: Option<Instant>,
}

impl Ending {
    pub(super) fn asked(&self, id: &str) -> bool {
        self.asked.as_ref().is_some_and(|(own, _)| own == id)
    }

    fn send(&mut self, lines: &mut Ports, s: &str, start: &str) {
        let now = Instant::now();
        let Some(line) = lines.current(&self.binding.environment.machine_id) else {
            self.line = None;
            return;
        };
        if self.line.as_ref() != Some(&line) {
            (self.line, self.asked, self.absent) = (Some(line.clone()), None, None);
            (self.step, self.next, self.rounds) = (Step::Terminate, now, 0);
        }
        if (self.asked.as_ref()).is_some_and(|(_, at)| now.duration_since(*at) < REPEAT)
            || now < self.next
            || !lines.room(&line)
        {
            return;
        }
        let random = || RandomState::new().hash_one(now);
        let id = format!("stop-{:016x}{:016x}", random(), random());
        let invoke = |method: &str, params| Command::Invoke {
            invocation: p::Invocation {
                operation_id: id.clone(),
                method: method.into(),
                params,
            },
            wait_ms: p::MAX_WAIT_MS,
        };
        let process = &self.process;
        let command = match self.step {
            Step::Terminate => invoke(
                "process/terminate",
                serde_json::json!({"processId": process}),
            ),
            Step::Read => invoke(
                "process/read",
                serde_json::json!({"processId": process, "afterSeq": null, "maxBytes": 1, "waitMs": 0}),
            ),
            Step::Started => Command::Observe {
                operation_id: start.into(),
                wait_ms: 0,
            },
        };
        let request = Box::new(Request {
            service_id: self.service.clone(),
            machine_id: line.machine.clone(),
            action: Action::Call {
                session_id: s.into(),
                binding: Box::new(self.binding.clone()),
                command,
            },
        });
        let command = Control::Execution {
            request_id: id.clone(),
            request,
        };
        self.asked = lines
            .send(&line, Frame::Command { command })
            .then_some((id, now));
    }

    #[cfg(test)]
    pub(super) fn due(&mut self) {
        self.next = Instant::now();
    }

    fn later(&mut self) {
        self.step = Step::Terminate;
        self.next = Instant::now() + Duration::from_secs((1 << self.rounds.min(5)).min(30));
        self.rounds += 1;
    }

    /// Whether the command is gone.
    fn heard(&mut self, response: &Response) -> bool {
        self.asked = None;
        let outcome = match response {
            // What kept the workspace is gone, and its commands with it.
            Response::Refused {
                reason: Refusal::EnvironmentLost,
            }
            | Response::Call {
                response:
                    p::Response::Refused {
                        reason: p::Refusal::EnvironmentLost,
                    },
            } => return true,
            Response::Call {
                response: p::Response::Operation { outcome },
            } => outcome,
            _ => {
                self.later();
                return false;
            }
        };
        match (self.step, outcome) {
            (Step::Terminate, _) => self.step = Step::Read,
            (Step::Read, p::Outcome::Completed { reply }) => {
                if reply.pointer("/result/closed") == Some(&true.into()) {
                    return true;
                }
                // As the executor says it, and only for this process.
                let unknown = reply.pointer("/error/message").and_then(|m| m.as_str())
                    == Some(&format!("unknown process id {}", self.process));
                if !unknown {
                    self.later();
                } else if self.started {
                    return true;
                } else {
                    self.step = Step::Started;
                }
            }
            // It may have begun just after the look. Look again.
            (Step::Started, p::Outcome::Completed { .. }) => {
                self.started = true;
                self.step = Step::Terminate;
            }
            (Step::Started, p::Outcome::Missing) => {
                if self.absent.get_or_insert_with(Instant::now).elapsed() >= ABSENT {
                    return true;
                }
                self.later();
            }
            _ => self.later(),
        }
        false
    }
}

/// Where the workspace of a session to be deleted is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Closing {
    Done,
    Asked,
    Offline,
}

impl Network {
    /// Carry out what the ledger wants ended. Called from the dispatcher, never
    /// from a line. The ledger is asked before the table is taken.
    pub(crate) fn end_commands(&self) -> Result<()> {
        let gone = || anyhow::anyhow!("execution unavailable");
        let ended = std::mem::take(&mut self.table.lock().map_err(|_| gone())?.ended);
        if !ended.is_empty()
            && let Err(error) = storage::over(&self.db, &ended)
        {
            self.table.lock().map_err(|_| gone())?.ended.extend(ended);
            return Err(error);
        }
        let wanted = storage::wanted(&self.db)?;
        let mut t = self.table.lock().map_err(|_| gone())?;
        let t = &mut *t;
        // Only now the page would read that it is over.
        t.news.extend(
            ended
                .into_iter()
                .filter_map(|(s, what)| matches!(what, Ended::Start(_)).then_some(s)),
        );
        let mut old = std::mem::take(&mut t.stops);
        for w in wanted {
            let key = (w.session, w.start);
            let Some(binding) = w.binding.filter(|_| w.state != State::Closed) else {
                // It has no workspace, so nothing of it runs.
                t.ended.push((key.0, Ended::Start(key.1)));
                continue;
            };
            let mut e = old.remove(&key).unwrap_or_else(|| {
                t.news.insert(key.0.clone());
                Ending {
                    process: w.process,
                    service: w.service,
                    binding: binding.clone(),
                    line: None,
                    step: Step::Terminate,
                    asked: None,
                    next: Instant::now(),
                    rounds: 0,
                    started: false,
                    absent: None,
                }
            });
            // A lost workspace is replaced by another one.
            e.binding = binding;
            if w.state != State::Closing {
                e.send(&mut t.lines, &key.0, &key.1);
            }
            t.stops.insert(key, e);
        }
        t.news.extend(old.into_keys().map(|(s, _)| s));
        Ok(())
    }

    /// The sessions of one account whose page has to be told.
    pub(crate) fn stop_news(&self, mine: impl Fn(&str) -> bool) -> Vec<String> {
        let all = (self.table.lock()).map_or_else(|_| Default::default(), |t| t.news.clone());
        let all: Vec<_> = all.into_iter().filter(|s| mine(s)).collect();
        if let Ok(mut t) = self.table.lock() {
            t.news.retain(|s| !all.contains(s));
        }
        all
    }

    /// Whether this answer was to a question of above.
    pub(super) fn stopped_one(
        &self,
        t: &mut Table,
        line: &Line,
        id: &str,
        response: &Response,
    ) -> bool {
        let Table {
            stops,
            lines,
            ended,
            ..
        } = t;
        let Some((key, e)) = stops.iter_mut().find(|(_, e)| e.asked(id)) else {
            return false;
        };
        if e.line.as_ref() != Some(line) {
            return true;
        }
        if !e.heard(response) {
            e.send(lines, &key.0, &key.1);
            return true;
        }
        let key = key.clone();
        stops.remove(&key);
        ended.push((key.0, Ended::Start(key.1)));
        for dispatch in t.dispatch.values() {
            dispatch.notify_one();
        }
        true
    }

    /// The first step of a deletion for good. The caller knows that no worker
    /// is left and that nothing else speaks against it.
    pub(crate) fn close(&self, s: &str) -> Result<Closing> {
        let mut t = self
            .table
            .lock()
            .map_err(|_| anyhow::anyhow!("execution unavailable"))?;
        match t.sessions.get(s) {
            Some(Entry::Active(r)) if r.state == State::Closing => return Ok(Closing::Asked),
            // Its checkout is being made. That has an end.
            Some(Entry::Active(r)) if !r.pending.is_empty() => return Ok(Closing::Asked),
            _ => {}
        }
        t.sessions.remove(s);
        t.stops.retain(|(of, _), _| of != s);
        let Some((target, mut relay)) = self
            .stored(s)
            .map_err(|_| anyhow::anyhow!("execution unavailable"))?
        else {
            return Ok(Closing::Done);
        };
        if relay.state == State::Closed {
            return Ok(Closing::Done);
        }
        if relay.state == State::Held(Reason::UnconfirmedClose)
            && t.again.get(s).is_some_and(|at| Instant::now() < *at)
        {
            // Refused just now. It is not written and sent again at once.
            return Ok(Closing::Asked);
        }
        let Some(line) = t.lines.current(&target.code) else {
            return Ok(Closing::Offline);
        };
        relay.code = Some(line);
        relay.worker = None;
        relay.close(&mut t.lines)?;
        t.sessions.insert(s.into(), Entry::Active(Box::new(relay)));
        Ok(Closing::Asked)
    }
}
