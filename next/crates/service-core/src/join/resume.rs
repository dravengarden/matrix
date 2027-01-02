//! Evaluate Resume and Start against one revision. Only the combined decision
//! reaches the journal. Losing a proposal leaves the old hold intact.
use super::*;
use std::sync::Mutex;

#[derive(Clone)]
pub(super) struct Restart {
    revision: u64,
    /// The commands of this decision, each with the state it leaves.
    steps: Vec<Value>,
    staged: Arc<Mutex<Vec<String>>>,
}

impl Restart {
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }
}

impl Joined {
    // Exit is applied before recovery retires unsent writes to that worker.
    // Their NotWritten results also advance the revision used by Resume.
    pub(super) fn finishing_end(&self, session: &str) -> Result<bool> {
        let pending = self.db.read_with(|tx| {
            Ok(tx.kept_row(
                "SELECT EXISTS(SELECT 1 FROM service_runs r JOIN service_ends USING(session,epoch)
                 WHERE session=?1 AND (r.exited=0
                   OR EXISTS(SELECT 1 FROM service_ops o WHERE o.session=?1 AND o.attempt IS NOT NULL
                     AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=o.attempt))
                   OR EXISTS(SELECT 1 FROM service_retired WHERE session=?1 AND pending=1)))",
                [session],
                |r| r.get::<_, bool>(0),
            )?)
        })?;
        if pending {
            return Ok(true);
        }
        // A prompt that never left waits again. Its old write must be settled.
        // Ask for the worker first: a list does this for each of its rows.
        let exited = self
            .db
            .read_with(|tx| machine::view(tx, session))?
            .is_some_and(|v| v.exited);
        let mut cursor = exited.then_some(0);
        while let Some(after) = cursor {
            let page = self.db.unclaimed(after, 64)?;
            cursor = page.last().map(|last| last.cursor);
            if page
                .iter()
                .any(|p| p.actor == key(session) && p.effect.kind == "write_prompt")
            {
                return Ok(true);
            }
        }
        Ok(self.db.next(&key(session), (self.now)())?.is_some())
    }

    pub(super) fn resume_start(
        &self,
        session: &str,
        reg: &mut Registration,
    ) -> Result<Option<Restart>> {
        if self.finishing_end(session)? {
            self.wake_dispatch();
            bail!(BUSY);
        }
        let turn = self
            .db
            .read(&key(session), None)?
            .context("unknown session")?;
        let state: Value = serde_json::from_str(&turn.proposal.state)?;
        let cursor = &state["cursor"];
        if cursor["phase"] != "cold" {
            ensure!(
                cursor["phase"] != "uncertain"
                    && cursor["phase"] != "starting"
                    && cursor["phase"] != "writing",
                "worker not resolved"
            );
            ensure!(
                cursor["stopped"] == true,
                "not accepted: session is not stopped"
            );
            return Ok(None);
        }
        ensure!(
            !self
                .db
                .read_with(|tx| machine::view(tx, session))?
                .is_some_and(|v| v.missing_conversation()),
            "not accepted: the previous provider conversation cannot be resumed"
        );
        ensure!(
            self.db
                .read_with(|tx| Ok(match machine::view(tx, session)? {
                    Some(v) => anyway::late_worker(tx, &v)?.is_none(),
                    None => true,
                }))?,
            "not accepted: a worker started after all. End it first"
        );
        ensure!(
            matches!((self.gate)(session), StartGate::Open),
            "not accepted: start waiting for admission"
        );
        let pin = self
            .catalog
            .pin(&reg.provider)
            .context("unavailable provider")?;
        reg.digest = pin.digest().into();
        reg.idle_restart = self.idle_plugins.contains(&reg.digest);
        let start = json!({"tag":"start","provider":idle::provider_data(reg),"admission":self.admission(session,false)});
        Ok(Some(Restart {
            revision: turn.expected_rev + 1,
            steps: vec![json!({"tag":"resume","by":"person"}), start],
            staged: Arc::default(),
        }))
    }
}

impl Joined {
    /// Trash ended the worker after a stop. The queue still waits for a
    /// person, whose next prompt goes behind it and starts the worker.
    pub(super) fn rested(&self, session: &str) -> Result<bool> {
        if !self.db.read_with(|tx| {
            Ok(tx.kept_row(
                "SELECT EXISTS(SELECT 1 FROM service_ends JOIN service_runs USING(session,epoch)
                 WHERE session=? AND effect GLOB 'end:idle:*')",
                [session],
                |r| r.get::<_, bool>(0),
            )?)
        })? {
            return Ok(false);
        }
        let Some(turn) = self.db.read(&key(session), None)? else {
            return Ok(false);
        };
        let state: Value = serde_json::from_str(&turn.proposal.state)?;
        Ok(state["cursor"]["stopped"] == true && state["normal_idle"] != true)
    }

    /// The child of a call rests after a full stop by this same caller. Its
    /// next call lifts that stop, as a person's next prompt would. With a
    /// waiting prompt or anything unclear the stop stays for a person.
    pub(super) fn may_go_on(&self, caller: &Principal, session: &str) -> Result<bool> {
        let (_, state) = self.latest(session)?;
        Ok(pausing::queue(&state).is_empty()
            && state["restored"] != true
            && state["cursor"]["missing_until"] == 0
            && self.db.read_with(|tx| {
                Ok(calls::stopped_by(tx, caller, session)?
                    && machine::view(tx, session)?.is_some_and(|v| {
                        v.exited && !v.uncertain_effect && v.uncertain_sequence.is_none()
                    }))
            })?)
    }
}

impl Restart {
    /// Take this prompt first, all in one decision.
    pub(super) fn after(mut self, prompt: &Value) -> Self {
        self.steps.insert(0, prompt.clone());
        self
    }
    pub(super) fn gate(&self) -> &Value {
        &self.steps[self.steps.len() - 1]
    }
    pub(super) fn done(&self) -> bool {
        self.staged.lock().unwrap().len() + 1 >= self.steps.len()
    }
    pub(super) fn prepare(
        &self,
        revision: u64,
        state: &mut String,
        input: &mut a::Input,
    ) -> Result<()> {
        ensure!(revision == self.revision, CHANGED);
        let staged = self.staged.lock().unwrap();
        if let Some(prior) = staged.last() {
            state.clone_from(prior);
        }
        *input = a::Input::Message(a::Message {
            tag: a::MessageTag::Message,
            payload: self.steps[staged.len()].to_string(),
        });
        Ok(())
    }
    pub(super) fn stage(&self, proposal: &a::Proposal) -> Result<bool> {
        if self.done() {
            ensure!(
                proposal
                    .effects
                    .first()
                    .is_some_and(|e| e.kind == "start_worker"),
                "not accepted: no start proposed"
            );
            return Ok(false);
        }
        ensure!(
            proposal.effects.is_empty(),
            "unexpected action on cold resume"
        );
        self.staged.lock().unwrap().push(proposal.state.clone());
        Ok(true)
    }
}
