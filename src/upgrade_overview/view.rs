//! Closed, caller-scoped projection for the stateless worker. Never serialize raw inventory.
use super::*;
use serde_json::{Value, json};
mod references;

impl OverviewSnapshot {
    /// The internal descriptor is distinct from the existing HTTP wire name.
    pub fn public_answer(mut answer: Value) -> Result<Value> {
        ensure!(
            answer["schema"] == "matrix.upgrade-overview/v1",
            "unexpected view schema"
        );
        answer["schema"] = json!(OVERVIEW_SCHEMA);
        Ok(answer)
    }

    pub fn attach_history(
        &mut self,
        installs: Vec<InstallOperation>,
        uninstalls: Vec<Operation>,
        scope: &PrincipalScope,
        limit: usize,
    ) {
        let mut rows = operation_rows(installs, uninstalls, scope);
        rows.sort_by(|a, b| {
            (b.created_at_ms, &b.operation_id, b.kind).cmp(&(
                a.created_at_ms,
                &a.operation_id,
                a.kind,
            ))
        });
        let limit = limit.clamp(1, 50);
        self.history_more = rows.len() > limit;
        self.lookahead = rows.get(limit).cloned();
        rows.truncate(limit);
        self.operations = Some(rows);
    }

    /// Exactly the same cached fleet and fresh frontier as the Rust answer.
    /// A cache entry created before shadowing began has no view projection.
    pub fn view_input(
        &self,
        query: &ResolvedUpgradeQuery,
        unresolved: &UnresolvedOperations,
        fences: &LifecycleObservations,
    ) -> Option<Value> {
        let mut input = self.inventory.as_deref()?.clone();
        let history: Vec<_> = query
            .operations
            .iter()
            .flat_map(|op| {
                self.operations.iter().flatten().chain(self.lookahead.iter()).map(move |row|json!({
                "row":row,"cursor":op.next_cursor(row.created_at_ms,&row.operation_id,row.kind)
            }))
            })
            .collect();
        let observations: Vec<_> = fences
            .iter()
            .map(|((machine, plugin), fence)| {
                let state = match fence {
                    LifecycleObservation::NeedsReconcile => "needs_reconcile",
                    LifecycleObservation::Installing => "installing",
                    LifecycleObservation::Uninstalling => "uninstalling",
                };
                json!({"machine_id":machine,"plugin_id":plugin,"state":state})
            })
            .collect();
        let service = &self.service;
        let live = json!({
            "query":query.echo(), "generated_at_ms":self.generated_at_ms,
            "component_release":service.component_release, "controller_version":service.controller_version,
            "convergence_freeze":service.convergence_freeze,"desired_manifest_errors":service.desired_manifest_errors,
            "fences":observations,"history":history,"unresolved":unresolved.rows,
            "unresolved_total":unresolved.total,"trailing":self.trailing
        });
        input.as_object_mut()?.extend(live.as_object()?.clone());
        Some(input)
    }
}

impl FleetPlan {
    pub(super) fn inventory(
        &self,
        catalog: &PluginCatalog,
        desired: &Generation<PluginDesiredState>,
        components: &DesiredComponents,
        admissions: &BTreeMap<(String, String), Admission>,
    ) -> Value {
        let enabled: Vec<_> = crate::plugin::first_party_plugins()
            .iter()
            .filter(|p| catalog.plugin_enabled(&p.id))
            .map(|p| json!({"id":p.id,"version":p.version,"publisher":p.publisher}))
            .collect();
        let entries:Vec<_>=self.entries.iter().map(|e|json!({
            "plugin_id":e.plugin_id,"plugin_kind":e.plugin_kind,"plugin_version":e.plugin_version,
            "artifact_digest":e.artifact_digest,"ready":ready(e),"publisher":e.publisher,
            "min_plugin_sdk":min_sdk(e),"supported_platforms":e.supported_platforms
        })).collect();
        let targets: Vec<_> = components
            .iter()
            .map(|d| json!({"id":d.id,"version":d.version}))
            .collect();
        let machines: Vec<_> = self
            .machines
            .iter()
            .zip(&self.plans)
            .map(|(m, p)| machine(m, p, desired.value.machine(&m.id), admissions))
            .collect();
        json!({"enabled":enabled,"catalog":entries,"desired":targets,"loaded_at_ms":components.loaded_at_ms,"machines":machines})
    }
}

fn machine(
    m: &MachineSummary,
    plan: &MachinePlan,
    declared: Option<&MachinePlugins>,
    admissions: &BTreeMap<(String, String), Admission>,
) -> Value {
    let mut observations = Vec::new();
    for step in &plan.steps {
        let action = match step.kind {
            StepKind::Install => "install",
            StepKind::Upgrade => "upgrade",
        };
        let admission = match admissions.get(&(m.id.clone(), step.plugin.clone())) {
            Some(Admission::Ready) => "ready",
            Some(Admission::Incompatible) => "incompatible",
            _ => "no_target",
        };
        observations.push(json!({"plugin_id":step.plugin,"plan":action,"admission":admission}));
    }
    for row in &plan.removals {
        observations.push(json!({"plugin_id":row.plugin,"plan":"remove"}));
    }
    for row in &plan.skipped {
        let reason = match row.skip_reason {
            SkipReason::Leases { .. } => "leases",
            SkipReason::AheadOfCatalog => "ahead",
            SkipReason::NoPlatformRelease { .. } => "no_platform",
            SkipReason::UnlistedKept => "kept",
        };
        observations.push(json!({"plugin_id":row.plugin,"plan":reason}));
    }
    let plugins:Vec<_>=m.plugins.iter().map(|p|{
        let mut row=json!({"plugin_id":p.plugin_id,"plugin_kind":p.plugin_kind,"state":p.state,
            "plugin_version":p.plugin_version,"generation_digest":p.generation_digest,
            "active_session_leases":p.active_session_leases});
        if let Some(rollback)=&p.rollback_generation_digest {row["rollback_generation_digest"]=json!(rollback);}
        row
    }).collect();
    let components:Vec<_>=m.components.iter().map(|c|{
        let mut row=json!({"id":c.id,"state":c.state,"version":c.version,"generation":c.generation,
            "digest":c.digest,"active_leases":c.active_leases,"superseded":c.superseded_by.is_some()});
        if let Some(update)=&c.update {row["update"]=json!(update);}
        if let Some(rollback)=&c.rollback_generation {row["rollback_generation"]=json!(rollback);}
        row
    }).collect();
    let mut convergence = m.convergence.clone();
    for row in &mut convergence {
        if let Some(detail) = &mut row.detail {
            *detail = crate::observability::redact_message(detail);
        }
    }
    json!({
        "id":m.id,"display_name":m.display_name,"platform":m.platform,"architecture":m.architecture,
        "local":m.local,"status":m.status,"connected":m.connected,"plugin_lifecycle":m.plugin_lifecycle,
        "plugin_sdk":m.plugin_contracts.clone().map(SdkSummary::from),"active_sessions":m.active_sessions,
        "components":components,"convergence":convergence,"pending_updates":m.pending_updates,
        "plugins":plugins,"declared":declared.map(|d|&d.plugins),"observations":observations
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn view_release_replay_matches_rust() {
        let replay: Value = serde_json::from_str(include_str!(
            "../../actors/upgrade-overview/tests/replay.json"
        ))
        .unwrap();
        let turn = &replay["turns"][0];
        let snapshot = OverviewSnapshot {
            generated_at_ms: 10,
            service: ServiceOverview {
                component_release: "fixture".into(),
                controller_version: "1".into(),
                ..Default::default()
            },
            inventory: Some(std::sync::Arc::new(
                json!({"loaded_at_ms":1,"catalog":[],"enabled":[],"desired":[],"machines":[]}),
            )),
            ..Default::default()
        };
        let query = OverviewQuery::default()
            .resolve(12, &PrincipalScope::Admin)
            .unwrap();
        let fences = BTreeMap::from([(
            ("absent".into(), "tool".into()),
            LifecycleObservation::NeedsReconcile,
        )]);
        let unresolved = UnresolvedOperations::default();
        assert_eq!(
            snapshot.view_input(&query, &unresolved, &fences).unwrap(),
            turn["input"]["facts"][0]
        );
        OverviewSnapshot::check_view_references(
            &turn["input"]["facts"][0],
            &turn["expect"]["events"][0],
        )
        .unwrap();
        assert_eq!(
            snapshot.project(&query, unresolved, &fences).unwrap(),
            OverviewSnapshot::public_answer(turn["expect"]["events"][0].clone()).unwrap()
        );
    }

    #[test]
    fn view_release_inventory_does_not_forward_raw_identity_or_receipts() {
        use crate::plugin_operation::installation::{self, InstallPhase};
        let mut snapshot = OverviewSnapshot {
            inventory: Some(std::sync::Arc::new(json!({}))),
            ..Default::default()
        };
        let scope = PrincipalScope::Admin;
        let query = OverviewQuery {
            compact: false,
            operations_limit: 1,
            ..Default::default()
        }
        .resolve(1000, &scope)
        .unwrap();
        let operations = ["op-a", "op-b"].map(|id| {
            let mut intent = installation::fixture(id);
            intent.actor = Actor::Product {
                user_id: "hidden-owner".into(),
            };
            InstallOperation {
                intent,
                phase: InstallPhase::Installing,
                created_at_ms: 2,
                updated_at_ms: 3,
                problem: None,
                attention_from: None,
                machine_receipt: None,
            }
        });
        snapshot.attach_history(operations.to_vec(), vec![], &scope, 1);
        let fact = snapshot
            .view_input(&query, &UnresolvedOperations::default(), &BTreeMap::new())
            .unwrap();
        assert_eq!(fact["history"].as_array().unwrap().len(), 2);
        assert_eq!(fact["history"][0]["row"]["initiator"], "other_product");
        let bytes = fact.to_string();
        for private in ["hidden-owner", "machine_receipt", "intent"] {
            assert!(!bytes.contains(private));
        }
        let expected = snapshot
            .project(&query, UnresolvedOperations::default(), &BTreeMap::new())
            .unwrap();
        assert_eq!(
            expected["operations_next_cursor"],
            fact["history"][0]["cursor"]
        );
    }
}
