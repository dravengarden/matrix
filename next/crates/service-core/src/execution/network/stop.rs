//! What a person can end while a part is away: the commands of a session
//! whose worker Machine is gone, and the workspace of a deleted session.
use super::*;

/// What a session whose worker Machine went away still has on the other one.
pub(super) struct Left {
    line: Line,
    service: String,
    binding: BindingV1,
    pub(super) started: Vec<String>,
    /// Set once a person wanted it to stop.
    at: Option<Instant>,
    pub(super) asked: HashMap<String, String>,
    /// What the page was told last.
    shown: Option<Stopped>,
}

impl Left {
    fn news(&self) -> Option<Stopped> {
        self.at
            .map(|_| self.told())
            .filter(|told| self.shown != Some(*told))
    }
    fn told(&self) -> Stopped {
        if self.started.is_empty() {
            Stopped::Ended
        } else {
            Stopped::Asked
        }
    }
}

/// Stop, as far as the Machine with the files has confirmed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stopped {
    Asked,
    Ended,
}

/// Where the workspace of a session to be deleted is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Closing {
    Done,
    Asked,
    Offline,
}

impl Network {
    /// The worker Machine of these sessions is gone. Their commands go on.
    pub(super) fn leave(&self, t: &mut Table, line: &Line) {
        let Table { sessions, left, .. } = t;
        for (s, entry) in sessions {
            let Entry::Active(r) = entry else { continue };
            if r.intent.runtime.machine_id == line.machine
                && let (Some(code), Some(binding)) = (&r.code, &r.binding)
            {
                left.insert(
                    s.clone(),
                    Left {
                        line: code.clone(),
                        service: r.service.clone(),
                        binding: binding.clone(),
                        started: std::mem::take(&mut r.started),
                        at: None,
                        asked: HashMap::new(),
                        shown: None,
                    },
                );
            }
        }
    }

    /// Sessions whose worker Machine is away while commands of theirs may run,
    /// and those whose page does not know yet that they ended.
    pub(crate) fn unstopped(&self) -> Vec<String> {
        self.table.lock().map_or(vec![], |t| {
            let open = t
                .left
                .iter()
                .filter(|(_, l)| !l.started.is_empty() || l.news().is_some());
            open.map(|(s, _)| s.clone()).collect()
        })
    }

    /// Whether the page has to be told. Says so once.
    pub(crate) fn stop_news(&self, s: &str) -> bool {
        self.table.lock().is_ok_and(|mut t| {
            t.left.get_mut(s).is_some_and(|l| {
                let news = l.news();
                l.shown = news.or(l.shown);
                news.is_some()
            })
        })
    }

    /// A person stopped the turn and its worker cannot hear it. Its commands
    /// end on the Machine with the files. Ending one twice changes nothing, so
    /// this is asked again until it is confirmed.
    pub(crate) fn stop(&self, s: &str) -> Result<Option<Stopped>> {
        let mut t = self
            .table
            .lock()
            .map_err(|_| anyhow::anyhow!("execution unavailable"))?;
        let Table { lines, left, .. } = &mut *t;
        let Some(l) = left.get_mut(s) else {
            return Ok(None);
        };
        let now = Instant::now();
        if l.at
            .is_some_and(|at| l.started.is_empty() || now < at + 2 * AGAIN)
        {
            return Ok(Some(l.told()));
        }
        l.at = Some(now);
        l.asked.clear();
        if let Some(line) = lines.current(&l.line.machine) {
            l.line = line.clone();
            for process in &l.started {
                let id: String = self.db.read_with(|tx| {
                    Ok(
                        tx.query_row("SELECT 'stop-'||lower(hex(randomblob(16)))", [], |r| {
                            r.get(0)
                        })?,
                    )
                })?;
                let action = Action::Call {
                    session_id: s.into(),
                    binding: Box::new(l.binding.clone()),
                    command: Command::Invoke {
                        invocation: p::Invocation {
                            operation_id: id.clone(),
                            method: "process/terminate".into(),
                            params: serde_json::json!({"processId": process}),
                        },
                        wait_ms: p::MAX_WAIT_MS,
                    },
                };
                let request = Box::new(Request {
                    service_id: l.service.clone(),
                    machine_id: line.machine.clone(),
                    action,
                });
                let command = Control::Execution {
                    request_id: id.clone(),
                    request,
                };
                if !lines.room(&line) || !lines.send(&line, Frame::Command { command }) {
                    break;
                }
                l.asked.insert(id, process.clone());
            }
        }
        Ok(Some(l.told()))
    }

    /// Whether this answer was to a stop of above.
    pub(super) fn stopped_one(
        &self,
        t: &mut Table,
        line: &Line,
        id: &str,
        response: &Response,
    ) -> bool {
        let Some((s, l)) = (t.left.iter_mut()).find(|(_, l)| l.asked.contains_key(id)) else {
            return false;
        };
        if l.line != *line {
            return true;
        }
        let process = l.asked.remove(id);
        let ended = matches!(
            response,
            Response::Call {
                response: p::Response::Operation {
                    outcome: p::Outcome::Completed { .. }
                } | p::Response::Refused {
                    reason: p::Refusal::EnvironmentLost
                }
            } | Response::Refused {
                reason: Refusal::EnvironmentLost
            }
        );
        if ended {
            l.started.retain(|p| Some(p) != process.as_ref());
        }
        let s = s.clone();
        self.wake(t, &s);
        true
    }

    pub(crate) fn stopped(&self, s: &str) -> Option<Stopped> {
        let t = self.table.lock().ok()?;
        let l = t.left.get(s)?;
        l.at.map(|_| l.told())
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
        t.left.remove(s);
        let Some((target, mut relay)) = self
            .stored(s)
            .map_err(|_| anyhow::anyhow!("execution unavailable"))?
        else {
            return Ok(Closing::Done);
        };
        if relay.state == State::Closed {
            return Ok(Closing::Done);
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
