//! A Codex turn whose old access failed stays finished. Once the Machine
//! confirms a newer credential, only subsequent work may wake the session.
use super::*;
use machine_link::View;
use machine_wire::{Frame, MachineFrame, RuntimeEvent as Event};

#[derive(Default)]
pub(super) struct Tracking {
    active: BTreeMap<String, SentPrompt>,
    refused: BTreeMap<String, SentPrompt>,
}

#[derive(Clone)]
struct SentPrompt {
    worker: String,
    epoch: u64,
    number: u64,
    attempt: String,
    turn: Option<String>,
    position: u64,
    warnings: Vec<u64>,
}

impl Tracking {
    // The launch's generation can name a much older conversation home.
    // Remember the credential at dispatch. Without that evidence (including
    // after restart) retain the ordinary, person-controlled recovery.
    pub(super) fn sent(&mut self, v: &View, number: Option<u64>, attempt: &str) {
        let s = &v.binding.launch.session_id;
        self.refused.remove(s);
        self.active.remove(s);
        if let (Some(worker), Some(number)) = (&v.binding.worker, number) {
            self.active.insert(
                s.clone(),
                SentPrompt {
                    worker: worker.clone(),
                    epoch: v.binding.epoch,
                    number,
                    attempt: attempt.into(),
                    turn: None,
                    position: v.cursor(),
                    warnings: vec![],
                },
            );
        }
    }
    pub(super) fn observe(&mut self, f: &MachineFrame) {
        let MachineFrame::Runtime {
            frame:
                Frame::WorkerEvent {
                    session_id: s,
                    worker_epoch,
                    agent_no: None,
                    runtime_seq: n,
                    event,
                    ..
                },
        } = f
        else {
            return;
        };
        let Some(t) = self.active.get_mut(s).or_else(|| self.refused.get_mut(s)) else {
            return;
        };
        if t.worker != *worker_epoch || *n <= t.position {
            return;
        }
        t.position = *n;
        if let Event::TurnStarted {
            turn_id,
            command_id,
        } = event
        {
            if *command_id == t.attempt {
                t.turn = Some(turn_id.clone())
            } else {
                self.active.remove(s);
                self.refused.remove(s);
            }
            return;
        }
        let Some(turn) = &t.turn else { return };
        let structured = provider_signals::credential_refused("codex", event);
        if structured && t.warnings.len() < 8 {
            t.warnings.push(*n);
        }
        if let Event::TurnEnded {
            turn_id,
            stop_reason,
            ..
        } = event
            && turn_id == turn
        {
            let failed = structured
                || matches!(
                    stop_reason.as_str(),
                    "error: Authentication required"
                        | "error: Provider authentication required - Codex credentials expired or were rejected. Reconnect the same Codex account in Settings > Providers, then retry this session. Matrix will reload its credentials without replacing the established session; switching accounts requires a new session.: \"Authentication required\""
                );
            if let Some(t) = self.active.remove(s)
                && failed
            {
                self.refused.insert(s.clone(), t);
            }
        }
    }
}

impl Joined {
    pub(crate) fn with_confirmed_credential(
        mut self,
        f: impl Fn() -> Option<u64> + Send + Sync + 'static,
    ) -> Self {
        self.confirmed_credential = Arc::new(f);
        self
    }
    pub(super) fn after_refresh(&self) -> Result<()> {
        if !self.vault
            || self.db.needs_review()
            || self.runtime.lock().unwrap().credentials.refused.is_empty()
        {
            return Ok(());
        }
        let Some(current) = (self.confirmed_credential)() else {
            return Ok(());
        };
        let pending = self.runtime.lock().unwrap().credentials.refused.clone();
        for (s, t) in pending {
            if current <= t.number || !matches!((self.gate)(&s), StartGate::Open) {
                continue;
            }
            let Some(v) = self.db.read_with(|tx| machine::view(tx, &s))? else {
                continue;
            };
            if !again::dead(&v)
                || v.binding.account != self.scope
                || v.binding.epoch != t.epoch
                || v.binding.worker.as_ref() != Some(&t.worker)
                || v.cursor() < t.position
                || v.turn.is_some()
                || v.uncertain_effect
                || v.uncertain_sequence.is_some()
                || !v.permissions.is_empty()
            {
                continue;
            }
            let Some(reg) = self.find_registration(&s)? else {
                continue;
            };
            if !reg.owner.signed_in() || reg.provider != "codex" || self.only_person(&reg) {
                continue;
            }
            let Some(record) = self.db.read(&key(&s), None)? else {
                continue;
            };
            let rev = record.expected_rev + 1;
            let state: Value = serde_json::from_str(&record.proposal.state)?;
            let cursor = &state["cursor"];
            if cursor["stopped"] == true || state["paused_by_stop"] == true {
                continue;
            }
            let queued = cursor["queue"].as_array().is_some_and(|q| !q.is_empty());
            if !queued
                && t.warnings.is_empty()
                && !self
                    .db
                    .read_with(|tx| Ok(again::unclaimed_prompt(tx, &s, &state)?.is_some()))?
            {
                continue;
            }
            let done = self.db.write_with(|tx| {
                if machine::view(tx, &s)?.as_ref() != Some(&v)
                    || !tx.query_row(
                        "SELECT max(revision) IS ? FROM log WHERE actor=?",
                        (rev, key(&s)),
                        |r| r.get::<_, bool>(0),
                    )?
                    || pausing::mark(tx, &s)?.is_some()
                    || manage::trashed(tx, &s)?.is_some()
                    || anyway::latest(tx, &s, &v)?.as_ref() != Some(&t.attempt)
                    || again::ending(tx, &s, &v)?
                    || again::wished(tx, &s)?
                {
                    return Ok(None);
                }
                shelved::open(tx, &s)?;
                // Keep the original warning keys against replay. Record a
                // resolution by renewal, never a person's Dismiss command.
                let owner = serde_json::to_vec(&reg.owner)?;
                for n in &t.warnings {
                    tx.execute(
                        "INSERT OR IGNORE INTO service_reviews
                         SELECT session,'renewed/'||id||'/'||?4,'refusal:'||id,?5
                         FROM service_answer_refusals
                         WHERE session=?1 AND worker=?2 AND position=?3",
                        (&s, &t.worker, n, current, &owner),
                    )?;
                }
                if (!queued && again::unclaimed_prompt(tx, &s, &state)?.is_none())
                    || manage::resting(tx, &s)?
                {
                    return Ok(Some(false));
                }
                let op = delivery::digest(&("renewed", &s, t.epoch, &t.attempt, current))?;
                if tx.execute(
                    "INSERT OR IGNORE INTO service_reviews VALUES(?,?,'renewed',?)",
                    (&s, &op, &owner),
                )? != 0
                {
                    tx.execute(
                        "INSERT INTO service_again VALUES(?,?,?,?)",
                        (&s, t.epoch, &op, &owner),
                    )?;
                }
                Ok(Some(true))
            })?;
            if let Some(starting) = done {
                let mut rt = self.runtime.lock().unwrap();
                let refused = &mut rt.credentials.refused;
                if let Some(x) = refused.get_mut(&s)
                    && x.attempt == t.attempt
                    && x.position == t.position
                {
                    if starting {
                        refused.remove(&s);
                    } else {
                        x.warnings.clear();
                    }
                }
                drop(rt);
                self.changed(&s);
            }
        }
        Ok(())
    }
}
