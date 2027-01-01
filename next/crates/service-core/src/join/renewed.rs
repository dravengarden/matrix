//! A Codex turn whose old access failed stays finished. Once the Machine
//! confirms a newer credential, only subsequent work may wake the session.
use super::*;
use machine_link::View;
use machine_wire::{Frame, MachineFrame, RuntimeEvent as Event};
use rusqlite::Transaction;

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
    manual: std::collections::BTreeSet<String>,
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
                    manual: Default::default(),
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
    // Capture before intake. A submission already in flight when the
    // failure arrives is queued work, not a fresh decision by the owner.
    pub(super) fn refused_attempt(&self, s: &str) -> Option<String> {
        self.runtime
            .lock()
            .unwrap()
            .credentials
            .refused
            .get(s)
            .map(|t| t.attempt.clone())
    }

    pub(super) fn requested_after_failure(&self, s: &str, attempt: &str, op: &str) {
        if let Some(t) = self.runtime.lock().unwrap().credentials.refused.get_mut(s)
            && t.attempt == attempt
        {
            t.manual.insert(op.into());
        }
        self.wake_dispatch();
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
            // Do the common blocked case under a read transaction. In
            // particular an unrelated review may remain open indefinitely.
            if !self
                .db
                .read_with(|tx| Ok(!t.warnings.is_empty() || can_release(tx, &s, &state, &t)?))?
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
                let mut changed = false;
                for n in &t.warnings {
                    changed |= tx.execute(
                        "INSERT OR IGNORE INTO service_reviews
                         SELECT session,'renewed/'||id||'/'||?4,'refusal:'||id,?5
                         FROM service_answer_refusals
                         WHERE session=?1 AND worker=?2 AND position=?3",
                        (&s, &t.worker, n, current, &owner),
                    )? != 0;
                }
                if !can_release(tx, &s, &state, &t)? {
                    return Ok(Some((false, changed)));
                }
                let op = delivery::digest(&("renewed", &s, t.epoch, &t.attempt, current))?;
                if tx.execute(
                    "INSERT OR IGNORE INTO service_reviews VALUES(?,?,'renewed',?)",
                    (&s, &op, &owner),
                )? != 0
                {
                    changed = true;
                    tx.execute(
                        "INSERT INTO service_again VALUES(?,?,?,?)",
                        (&s, t.epoch, &op, &owner),
                    )?;
                }
                Ok(Some((true, changed)))
            })?;
            if let Some((starting, changed)) = done {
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
                if changed {
                    self.changed(&s);
                }
            }
        }
        Ok(())
    }
}

// The existing recovery receipt doubles as a durable limit. A crash,
// cancellation, another rotation or a manual send cannot reset the limit.
fn can_release(tx: &Transaction<'_>, s: &str, state: &Value, t: &SentPrompt) -> Result<bool> {
    if manage::resting(tx, s)? {
        return Ok(false);
    }
    let head = again::unclaimed_prompt(tx, s, state)?
        .map(|(op, _)| op)
        .or_else(|| state["cursor"]["queue"][0].as_str());
    let Some(head) = head else { return Ok(false) };
    Ok(t.manual.contains(head) || !spent(tx, s)?)
}

fn spent(tx: &Transaction<'_>, s: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_reviews WHERE session=? AND input_id='renewed')",
        [s],
        |r| r.get(0),
    )?)
}

pub(super) fn completed(tx: &Transaction<'_>, s: &str, pos: &events::Position) -> Result<()> {
    if pos.payload["tag"] == "finished" && spent(tx, s)? {
        let frame: Value = serde_json::from_str(pos.event.raw())?;
        if frame["frame"]["event"]["stop_reason"]
            .as_str()
            .map(events::Ending::of)
            == Some(events::Ending::Finished)
        {
            tx.execute("UPDATE service_reviews SET input_id='renewed:finished' WHERE session=? AND input_id='renewed'",[s])?;
        }
    }
    Ok(())
}

#[test]
fn unbound_waits_without_writes_and_only_success_restores_release() -> Result<()> {
    let mut conn = rusqlite::Connection::open_in_memory()?;
    let tx = conn.transaction()?;
    manage::install(&tx)?;
    machine::install(&tx)?;
    tx.execute_batch(
        "CREATE TABLE service_reviews(session TEXT,operation TEXT,input_id TEXT,principal BLOB);",
    )?;
    let s = "n-test";
    let state = json!({"cursor":{"queue":["next"]}});
    let mut sent = SentPrompt {
        worker: "worker-1".into(),
        epoch: 1,
        number: 2,
        attempt: "a".into(),
        turn: Some("a".into()),
        position: 2,
        warnings: vec![],
        manual: Default::default(),
    };
    machine::flag(&tx, s, "worker-1", 1)?;
    for _ in 0..3 {
        assert!(!can_release(&tx, s, &state, &sent)?);
    }
    tx.execute(
        "INSERT INTO service_reviews VALUES(?,'dismiss','unbound:1',NULL)",
        [s],
    )?;
    assert!(can_release(&tx, s, &state, &sent)?);
    tx.execute(
        "INSERT INTO service_reviews VALUES(?,'used','renewed',NULL)",
        [s],
    )?;
    assert!(!can_release(&tx, s, &state, &sent)?);
    sent.manual.insert("other".into());
    assert!(!can_release(&tx, s, &state, &sent)?);
    sent.manual.insert("next".into());
    assert!(can_release(&tx, s, &state, &sent)?);
    sent.manual.clear();
    for (reason, ready) in [
        ("Cancelled", false),
        ("error: Authentication required", false),
        ("EndTurn", true),
    ] {
        let raw = json!({"type":"runtime","frame":{"type":"worker_event","session_id":s,"worker_epoch":"worker-1","runtime_seq":3,"event":{"event":"turn_ended","turn_id":"a","stop_reason":reason}}});
        let event = transcript::Stream::new(s, "worker-1")?.decode(raw.to_string())?;
        completed(
            &tx,
            s,
            &events::Position {
                input_id: "end".into(),
                worker: "worker-1".into(),
                event,
                payload: json!({"tag":"finished"}),
                sequence: 3,
                ended: Some("a".into()),
            },
        )?;
        assert_eq!(can_release(&tx, s, &state, &sent)?, ready);
    }
    Ok(())
}
