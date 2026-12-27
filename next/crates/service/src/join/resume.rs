//! Evaluate Resume and Start against one revision. Only the combined decision
//! reaches the journal. Losing a proposal leaves the old hold intact.
use super::*;
use std::sync::OnceLock;

#[derive(Clone)]
pub(super) struct Restart {
    revision: u64,
    start: Value,
    resumed: Arc<OnceLock<String>>,
}

impl Joined {
    pub(super) fn resume_start(
        &self,
        session: &str,
        reg: &mut Registration,
    ) -> Result<Option<Restart>> {
        if !idle::permits_idle(&reg.provider) {
            return Ok(None);
        }
        let turn = self
            .db
            .read(&key(session), None)?
            .context("unknown session")?;
        let state: Value = serde_json::from_str(&turn.proposal.state)?;
        let cursor = &state["cursor"];
        if cursor["phase"] != "cold" || !cursor["queue"].as_array().is_some_and(|q| !q.is_empty()) {
            return Ok(None);
        }
        let epoch = cursor["epoch"].as_u64().context("missing epoch")?;
        if !self.db.read_with(|tx| {
            Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_runs WHERE session=? AND epoch=? AND exited=1)",
            (session,epoch),|r|r.get::<_,bool>(0))?)
        })? {
            return Ok(None);
        }
        let pin = self
            .catalog
            .pin(&reg.provider)
            .context("unavailable provider")?;
        reg.digest = pin.digest().into();
        reg.idle_restart = self.idle_plugins.contains(&reg.digest);
        let start = json!({"tag":"start","provider":idle::provider_data(reg),"admission":self.admission(session)});
        Ok(Some(Restart {
            revision: turn.expected_rev + 1,
            start,
            resumed: Arc::default(),
        }))
    }
}

impl Restart {
    pub(super) fn gate(&self) -> &Value {
        &self.start
    }
    pub(super) fn prepare(
        &self,
        revision: u64,
        state: &mut String,
        input: &mut a::Input,
    ) -> Result<()> {
        ensure!(revision == self.revision, "session changed");
        let payload = if let Some(resumed) = self.resumed.get() {
            state.clone_from(resumed);
            self.start.to_string()
        } else {
            json!({"tag":"resume","by":"person"}).to_string()
        };
        *input = a::Input::Message(a::Message {
            tag: a::MessageTag::Message,
            payload,
        });
        Ok(())
    }
    pub(super) fn stage(&self, proposal: &a::Proposal) -> Result<bool> {
        if self.resumed.get().is_some() {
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
        self.resumed
            .set(proposal.state.clone())
            .map_err(|_| anyhow::anyhow!("already resumed"))?;
        Ok(true)
    }
}
