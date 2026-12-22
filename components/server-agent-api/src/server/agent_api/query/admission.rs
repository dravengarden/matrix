//! Pin bounded owner-visible keys before opening any resource. Refuse
//! overfull indexes as a whole so totals cannot be silently partial.
use super::*;
use cowboy::portolan::proposals;
const UNAVAILABLE: &str = "source_unavailable";

#[derive(Default)]
pub(super) struct Inputs {
    pub supply: Vec<(crate::store::supply::Pin, crate::store::supply::Card)>,
    pub supply_links: BTreeMap<String, Vec<String>>,
    pub keys: BTreeMap<&'static str, Vec<String>>,
    pub routes: BTreeMap<String, Vec<String>>,
    pub resources: BTreeMap<&'static str, Vec<(String, i64, i64)>>,
    pub history: i64,
    pub pins: BTreeMap<String, i64>,
    pub machines: usize,
    pub accounts: usize,
    pub policy_pairs: usize,
    pub proposals: BTreeMap<String, std::sync::Arc<proposals::Proposal>>,
    pub p10_is_owner: bool,
    pub p10_grantee_grants: Vec<crate::store::p10_management::P10GranteeGrantView>,
    pub p10_profiles: Vec<crate::store::p10_management::P10ManagementProfileRecord>,
    pub p10_current_bindings: Vec<crate::store::p10_management::P10CurrentTargetBinding>,
    pub p10_active_freezes: Vec<(String, String)>,
    pub p10_metrics: Option<crate::store::p10_management::P10OwnerAdmissionMetrics>,
    pub p10_connected_hosts: Vec<String>,
}
async fn automation_keys(h: &Reader<'_>) -> anyhow::Result<Vec<(String, i64, i64)>> {
    let Some(ledger) = h.state.automations.ledger_or_none()? else {
        return Ok(vec![]);
    };
    let found = ledger.list_automations(h.owner, true).await?;
    let mut keys: Vec<_> = found.into_iter().map(|a| (a.id, 0, 0)).collect();
    keys.sort();
    Ok(keys)
}

impl Plan {
    pub fn index_find(&self, name: &str) -> bool {
        self.q["from"] == name && self.direct(name).is_none()
    }
    pub fn sources(&self) -> &[Value] {
        self.q["diff"]
            .as_array()
            .map_or(std::slice::from_ref(&self.q["source"]), Vec::as_slice)
    }

    async fn pin_resources(
        &self,
        h: &Reader<'_>,
        name: &'static str,
        inputs: &mut Inputs,
    ) -> Result<usize> {
        let keys = if name == "automation" {
            automation_keys(h).await
        } else {
            let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
            db.card_resource_keys(h.owner, name).await
        };
        let keys = keys.map_err(refusal(UNAVAILABLE))?;
        if keys.len() > 300 {
            return Err(EXPENSIVE);
        }
        let ids = self.direct(name);
        let keys = keys
            .into_iter()
            .filter(|(id, ..)| ids.as_ref().is_none_or(|keys| keys.contains(id)))
            .collect::<Vec<_>>();
        let limit = indexes::binding_limit(self);
        let reads = keys
            .iter()
            .map(|(_, _, count)| 1 + limit.min(*count as usize))
            .sum::<usize>();
        inputs.resources.insert(name, keys);
        Ok(reads)
    }
    pub async fn pin(&mut self, h: &Reader<'_>) -> Result<()> {
        if self.q.get("describe").is_some() || self.q["explain"] == true {
            return Ok(());
        }
        let owner = h.owner;
        let db = h.state.store.as_ref().ok_or(UNAVAILABLE)?;
        let mut reads = 0;
        let mut inputs = Inputs::default();
        for source in self.sources() {
            if let Some(name) = source.as_str().and_then(|s| s.strip_prefix("proposal/")) {
                let proposal = proposals::lookup(&h.state.hub, owner, &h.session()?.id, name)
                    .ok_or(UNAVAILABLE)?;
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
                if !self.resolver.is_null() {
                    kinds.remove("route");
                    kinds.remove("session");
                    reads += 1;
                }
                if kinds.remove("runtime") {
                    kinds.insert("agent");
                }
                if kinds.contains("machine") || kinds.contains("workspace") {
                    let machines = db
                        .card_machine_keys(h.state.product_auth_enabled)
                        .await
                        .map_err(refusal(UNAVAILABLE))?;
                    inputs.machines = machines.len();
                    if kinds.contains("workspace") {
                        for (_, raw) in machines {
                            let ids: Vec<String> =
                                serde_json::from_str(&raw).map_err(refusal(UNAVAILABLE))?;
                            inputs.machines +=
                                h.state.machine_snapshots.visible_workspace_count(&ids);
                        }
                    }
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
                    reads += 1 + inputs.accounts
                        * if kinds
                            .iter()
                            .any(|k| matches!(*k, "account" | "identity" | "entitlement"))
                        {
                            7
                        } else {
                            1
                        };
                }
                if self.index_find("route") || kinds.contains("route") && kinds.contains("agent") {
                    indexes::routes(h, owner, &mut inputs).await?;
                    indexes::route_keys(self, &mut inputs);
                }
                for name in kinds {
                    let ids = match (name, self.direct(name)) {
                        ("agent", _) if !self.resolver.is_null() => {
                            resolution::candidates(self, h, owner, &mut inputs).await?
                        }
                        ("session" | "call" | "route", _) if self.index_find(name) => continue,
                        ("agent" | "session" | "route" | "call", Some(ids)) => ids,
                        ("session", _) => vec![h.session()?.id.clone()],
                        ("agent", _) => {
                            let mut keys = indexes::agent_keys(
                                self,
                                db.card_agent_index(owner)
                                    .await
                                    .map_err(refusal(UNAVAILABLE))?,
                            )?;
                            if self.kind.name == "route" {
                                let members =
                                    inputs.routes.values().flatten().collect::<BTreeSet<_>>();
                                keys.retain(|k| members.contains(k));
                            }
                            keys
                        }
                        ("route", _) => {
                            indexes::routes(h, owner, &mut inputs).await?;
                            inputs.routes.keys().cloned().collect()
                        }
                        ("machine" | "workspace" | "account" | "identity" | "entitlement", _) => {
                            continue;
                        }
                        ("skill" | "mcp_server" | "policy_profile" | "automation", _) => {
                            reads += self.pin_resources(h, name, &mut inputs).await?;
                            continue;
                        }
                        ("provider" | "offering" | "model", _) => {
                            reads += supply::pin(h, name, &mut inputs).await?;
                            continue;
                        }
                        _ => {
                            reads += self.take;
                            continue;
                        }
                    };
                    let per_key = match name {
                        "agent" if self.index_find("agent") => {
                            inputs.policy_pairs = db
                                .card_agent_policy_count(owner, &ids)
                                .await
                                .map_err(refusal(UNAVAILABLE))?;
                            // One compact decision per key plus control and caller
                            // policy per distinct backend/account, never per head.
                            reads += 2 * inputs.policy_pairs;
                            1
                        }
                        "agent" => 4, // definition, revision, account control and caller policy
                        "call" => 2,  // ledger record and dismissal
                        _ => 1,
                    };
                    reads += ids.len() * per_key;
                    inputs.keys.insert(name, ids);
                }
            }
        }
        if matches!(self.kind.name, "agent" | "account") {
            reads += self.refs.len();
        }
        reads += adapters::p10_facets::pin_p10_inputs(self, h, &mut inputs).await?;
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
