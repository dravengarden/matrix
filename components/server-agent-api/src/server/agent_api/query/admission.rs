//! Pin bounded owner-visible keys before opening any resource. Refuse
//! overfull indexes as a whole so totals cannot be silently partial.
use super::*;
use cowboy::portolan::proposals;
const UNAVAILABLE: &str = "source_unavailable";

#[derive(Default)]
pub(super) struct Inputs {
    pub keys: BTreeMap<&'static str, Vec<String>>,
    pub history: i64,
    pub machines: usize,
    pub accounts: usize,
    pub proposals: BTreeMap<String, std::sync::Arc<proposals::Proposal>>,
}
impl Plan {
    pub fn sources(&self) -> &[Value] {
        self.q["diff"]
            .as_array()
            .map_or(std::slice::from_ref(&self.q["source"]), Vec::as_slice)
    }

    pub async fn pin(&mut self, h: &Reader<'_>) -> Result<()> {
        if self.q.get("describe").is_some() || self.q["explain"] == true {
            return Ok(());
        }
        let owner = h.meta.owner_user_id.as_deref().ok_or("not_found")?;
        let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
        let mut reads = 0;
        let mut inputs = Inputs::default();
        for source in self.sources() {
            if let Some(name) = source.as_str().and_then(|s| s.strip_prefix("proposal/")) {
                let proposal =
                    proposals::lookup(&h.state.hub, owner, &h.meta.id, name).ok_or(UNAVAILABLE)?;
                reads += proposal.documents().len();
                inputs.proposals.insert(name.to_owned(), proposal);
            } else if source != "live" {
                inputs.history = db
                    .card_history_len(owner)
                    .await
                    .map_err(refusal(UNAVAILABLE))?;
                reads += inputs.history as usize;
            } else {
                let mut kinds = self.cost.kinds.clone();
                if kinds.remove("runtime") {
                    kinds.insert("agent");
                }
                if kinds.contains("machine") || kinds.contains("workspace") {
                    inputs.machines =
                        db.card_machine_count(
                            h.state.product_auth_enabled,
                            kinds.contains("workspace"),
                        )
                        .await
                        .map_err(refusal(UNAVAILABLE))? as usize;
                    reads += inputs.machines;
                }
                if kinds.contains("agent")
                    || kinds
                        .iter()
                        .any(|k| matches!(*k, "account" | "entitlement" | "identity"))
                {
                    inputs.accounts =
                        db.card_account_count(owner)
                            .await
                            .map_err(refusal(UNAVAILABLE))? as usize;
                    // Registry plus at most one verified Identity and Entitlement per Account.
                    reads += inputs.accounts * 3;
                }
                for name in kinds {
                    let ids = match (name, self.direct(name)) {
                        ("agent" | "session" | "route" | "call", Some(ids)) => ids,
                        ("session", _) => h.state.hub.card_session_ids(owner),
                        ("route", _) => db
                            .card_route_ids(owner)
                            .await
                            .map_err(refusal(UNAVAILABLE))?,
                        ("agent", _) => db
                            .card_agent_ids(owner)
                            .await
                            .map_err(refusal(UNAVAILABLE))?,
                        ("call", _) => db
                            .card_call_ids(&h.meta.id)
                            .await
                            .map_err(refusal(UNAVAILABLE))?,
                        ("machine" | "workspace" | "account" | "identity" | "entitlement", _) => {
                            continue;
                        }
                        ("model", _) => {
                            reads += adapters::models()?.len();
                            continue;
                        }
                        _ => {
                            reads += self.take;
                            continue;
                        }
                    };
                    reads += ids.len();
                    if name == "agent" && self.cost.kinds.contains("runtime") {
                        reads += ids.len();
                    }
                    inputs.keys.insert(name, ids);
                }
            }
        }
        self.cost.nodes = self.cost.nodes.max(
            reads
                + self.cost.expanded
                + if self.q["facet"] == "stream" {
                    self.take
                } else {
                    self.cost.heavy
                },
        );
        self.inputs = inputs;
        Ok(())
    }
}
