//! Callers supply authenticated identity, never a repository path. The
//! operation input is snapshotted before review and never read from Git.
use super::*;
use crate::portolan::authority::Effects;
use crate::store::{
    portolan::NotificationUpdate,
    preferences::{PreferenceChange, PreferenceResult},
};
use compiler::{Plan, Resolution, files::Files};
use std::collections::BTreeSet;

pub struct Caller<'a> {
    pub owner: &'a str,
    pub services: Option<&'a dyn super::owners::Owners>,
    pub defaults_hub: Option<&'a crate::core::Hub>,
    pub agent_session: Option<&'a str>,
}
impl Caller<'_> {
    async fn archive_fence(&self, archive: bool) -> Result<Option<impl Send + use<>>> {
        if !archive {
            return Ok(None);
        }
        let hub = self.defaults_hub.context("missing folder service")?;
        Ok(Some(
            hub.ordered_folder_change()
                .await
                .map_err(anyhow::Error::msg)?,
        ))
    }
}

pub struct Review {
    documents: Vec<serde_json::Value>,
    files: Files,
    base: i64,
    owner: String,
    session: Option<String>,
    plan: Plan,
    registry: Option<i64>,
}
impl Review {
    pub(in crate::portolan) fn proposal_owner(&self) -> &str {
        &self.owner
    }
    pub(in crate::portolan) fn proposal_documents(&self) -> Vec<serde_json::Value> {
        self.documents.clone()
    }
    pub fn registry_revision(&self) -> Option<i64> {
        self.registry
    }
    pub fn base(&self) -> i64 {
        self.base
    }
    pub fn plan(&self) -> &Plan {
        &self.plan
    }
}
fn reviewed_documents(
    mut originals: BTreeMap<String, serde_json::Value>,
    changes: &BTreeMap<String, serde_json::Value>,
) -> Vec<serde_json::Value> {
    for (key, impact) in changes {
        let Some((kind, id)) = key.split_once('/') else {
            continue;
        };
        if !matches!(kind, "agents" | "routes") {
            continue;
        }
        let doc = originals
            .entry(key.clone())
            .or_insert_with(|| serde_json::json!({"kind":kind,"id":id,"version":1,"fields":{}}));
        if impact["action"] == "delete" {
            *doc = serde_json::json!({"kind":kind,"id":id,"deleted":true});
            continue;
        }
        for (name, change) in impact["changes"].as_object().into_iter().flatten() {
            doc["fields"][name] = change["after"].clone();
        }
        if !impact["dependencies"].is_null() {
            doc["dependencies"] = impact["dependencies"].clone();
        }
    }
    originals
        .into_values()
        .filter(|v| matches!(v["kind"].as_str(), Some("agents" | "routes")))
        .collect()
}

fn retention(days: u64) -> Effects {
    Effects {
        choices: BTreeSet::new(),
        limits: BTreeMap::from([("earliest_deletion".into(), 365 - days)]),
    }
}
impl Mirror {
    async fn context(&self, caller: &Caller<'_>, files: &Files) -> Result<compiler::Context> {
        let (base, existing) = self.checkout(caller.owner).await?;
        let current = compiler::validate(&existing)?;
        let candidate = compiler::validate(files)?;
        let mut c = compiler::Context {
            owner: caller.owner.into(),
            base: base.try_into()?,
            human: caller.agent_session.is_none(),
            ..Default::default()
        };
        for key in current.0.keys() {
            c.originals
                .insert(key.clone(), current.0[key].document.clone());
            c.current
                .insert(key.clone(), current.revision(key).unwrap());
        }
        for (key, r) in &candidate.0 {
            if current.revision(key).is_some() && current.revision(key) == candidate.revision(key) {
                continue;
            }
            let (kind, id) = key.split_once('/').context("invalid identity")?;
            if kind == "defaults" {
                ensure!(caller.agent_session.is_none(), "person_only");
                self.defaults_context(
                    caller.defaults_hub.context("owner required")?,
                    key,
                    id,
                    &candidate,
                    &mut c,
                )
                .await?;
            }
            if kind == "routes" {
                self.route_context(caller, key, id, &candidate, &mut c)
                    .await?;
            }
            if kind == "agents" {
                self.agent_context(caller, key, id, &candidate, &mut c)
                    .await?;
            }
            if compiler::p10::is_p10_kind(kind) {
                self.p10_profile_context(caller, key, kind, id, &candidate, &mut c)
                    .await?;
            }
            if kind == "notifications" {
                let (rev, generation) = self
                    .store
                    .notification_revision(caller.owner, id)
                    .await?
                    .context("unknown binding")?;
                c.policy
                    .insert(format!("{key}/generation"), generation.try_into()?);
                c.policy.insert(key.clone(), rev.try_into()?);
                c.writable.insert(key.clone());
            }
            if kind == "preferences" {
                let scope = id.replace('-', "_");
                let prefs = self
                    .store
                    .preferences(caller.owner, &scope)
                    .await?
                    .context("unknown preference")?;
                c.policy.insert(key.clone(), prefs.revision.try_into()?);
                if matches!(
                    scope.as_str(),
                    "skills" | "doc_translation" | "context_rollover"
                ) {
                    let limit = crate::store::preferences::portable::blueprint_limits(
                        &prefs,
                        &r.document["fields"],
                    )
                    .context("unresolved preference authority")?;
                    let effects = |limits| Effects {
                        choices: BTreeSet::new(),
                        limits,
                    };
                    if limit
                        .after
                        .iter()
                        .any(|(key, n)| limit.before.get(key).is_none_or(|old| n > old))
                    {
                        ensure!(caller.agent_session.is_none(), "step_up_required");
                    }
                    c.resolved.insert(
                        key.clone(),
                        Resolution {
                            revision: candidate.revision(key).unwrap(),
                            before: effects(limit.before),
                            after: effects(limit.after),
                            // This local threshold changes no provider, account,
                            // model, or runtime. The inherited policy is the cap.
                            bounds: Some(std::array::from_fn(|_| effects(limit.ceiling.clone()))),
                            admissions: BTreeSet::new(),
                        },
                    );
                    c.writable.insert(key.clone());
                }
                if scope == "about" {
                    c.writable.insert(key.clone());
                }
                if scope == "trash" {
                    let before = crate::store::preferences::trash_retention_days(Some(&prefs));
                    let after = r.document["fields"]["retention_days"]
                        .as_u64()
                        .context("invalid retention")?;
                    c.resolved.insert(
                        key.clone(),
                        Resolution {
                            revision: candidate.revision(key).unwrap(),
                            before: retention(before.try_into()?),
                            after: retention(after),
                            bounds: Some([retention(1), retention(1), retention(1)]),
                            admissions: BTreeSet::new(),
                        },
                    );
                    c.writable.insert(key.clone());
                }
            }
        }
        Ok(c)
    }
    async fn agent_context(
        &self,
        caller: &Caller<'_>,
        key: &str,
        id: &str,
        candidate: &compiler::Candidate,
        c: &mut compiler::Context,
    ) -> Result<()> {
        let current = self
            .store
            .agent(caller.owner, id)
            .await?
            .context("unknown agent")?;
        ensure!(!current.archived, "archived agent");
        c.policy
            .insert(key.to_owned(), current.current_revision.try_into()?);
        let fields = &candidate.0[key].document["fields"];
        let before = &current.definition;
        let projected = caller
            .services
            .context("catalog required")?
            .agent_defaults(before, fields)?;
        let receipt = self.admission(caller, &projected, c).await?;
        if crate::store::agents::stable::requires_approval(before, &projected) {
            c.incomparable.insert(key.into());
        }
        c.agent_defaults.insert(key.into(), projected);
        let mut previous = Effects::default();
        let mut next = Effects::default();
        for (field, items) in [("tools", &before.tools), ("skills", &before.skills)] {
            let selections: Vec<String> = fields
                .get(field)
                .map(|v| serde_json::from_value(v.clone()))
                .transpose()?
                .unwrap_or_else(|| items.clone());
            ensure!(
                selections.iter().all(|item| items.contains(item)),
                "unresolved agent reference"
            );
            previous
                .choices
                .extend(items.iter().map(|v| format!("{field}/{v}")));
            next.choices
                .extend(selections.iter().map(|v| format!("{field}/{v}")));
        }
        if fields["delete"] == true {
            next = Effects::default();
        }
        c.resolved.insert(
            key.to_owned(),
            Resolution {
                revision: candidate.revision(key).unwrap(),
                bounds: None,
                admissions: BTreeSet::from([receipt]),
                before: previous,
                after: next,
            },
        );
        c.writable.insert(key.to_owned());
        Ok(())
    }
    async fn route_context(
        &self,
        caller: &Caller<'_>,
        key: &str,
        id: &str,
        candidate: &compiler::Candidate,
        c: &mut compiler::Context,
    ) -> Result<()> {
        let owner = caller.owner;
        let route = self
            .store
            .agent_route(owner, id)
            .await?
            .context("unknown route")?;
        let ids: Vec<String> =
            serde_json::from_value(candidate.0[key].document["fields"]["agent_ids"].clone())?;
        ensure!(
            crate::store::portolan::routes::narrowing(&route.agent_ids, &ids),
            "route widening"
        );
        if let Some(value) = candidate.0[key].document["fields"].get("overlay") {
            let next: crate::store::reader_floor::RouteOverlay =
                serde_json::from_value(value.clone())?;
            next.validate()?;
            if route.overlay.as_ref().is_some_and(|old| {
                next.allowed_models
                    .iter()
                    .any(|m| !old.allowed_models.contains(m))
            }) {
                c.incomparable.insert(key.into());
            }
        }
        let mut admissions = BTreeSet::new();
        for member in &ids {
            let agent = self
                .store
                .agent(owner, member)
                .await?
                .context("unknown agent")?;
            ensure!(!agent.archived, "archived route member");
            let pin = route
                .pins
                .as_ref()
                .and_then(|p| p.get(member))
                .copied()
                .unwrap_or(agent.current_revision);
            let selected = if candidate.0[key].document["fields"]["pin_heads"] == true {
                agent.current_revision
            } else {
                pin
            };
            let definition = self
                .store
                .agent_revision(owner, member, selected)
                .await?
                .context("dangling pin")?;
            if selected != pin {
                let previous = self
                    .store
                    .agent_revision(owner, member, pin)
                    .await?
                    .context("missing previous pin")?;
                ensure!(
                    super::owners::compatible_pin(previous, &definition),
                    "unresolved change of pin authority"
                );
            }
            admissions.insert(self.admission(caller, &definition, c).await?);
            c.policy
                .insert(format!("agents/{member}"), selected.try_into()?);
        }
        c.policy.insert(key.into(), route.revision.try_into()?);
        let before = Effects {
            choices: route.agent_ids.into_iter().collect(),
            ..Effects::default()
        };
        let after = Effects {
            choices: ids.into_iter().collect(),
            ..Effects::default()
        };
        c.resolved.insert(
            key.into(),
            Resolution {
                revision: candidate.revision(key).unwrap(),
                bounds: None,
                admissions,
                before,
                after,
            },
        );
        c.writable.insert(key.into());
        Ok(())
    }
    pub async fn plan(&self, caller: &Caller<'_>, files: Files) -> Result<Review> {
        let c = self.context(caller, &files).await?;
        let plan = compiler::plan(&files, &c)?;
        ensure!(plan.impact.len() == 1, "expected one owner mutation");
        Ok(Review {
            documents: reviewed_documents(c.originals, &plan.impact),
            files,
            owner: caller.owner.into(),
            session: caller.agent_session.map(String::from),
            base: c.base.try_into()?,
            registry: c
                .policy
                .get("registry")
                .copied()
                .map(i64::try_from)
                .transpose()?,
            plan,
        })
    }
    pub async fn apply(&self, caller: &Caller<'_>, review: &Review, operation: &str) -> Result<()> {
        self.apply_confirmed(caller, review, operation, None).await
    }
    pub async fn apply_confirmed(
        &self,
        caller: &Caller<'_>,
        review: &Review,
        operation: &str,
        confirmation: Option<crate::store::portolan::Confirmation<'_>>,
    ) -> Result<()> {
        ensure!(
            caller.owner == review.owner && caller.agent_session == review.session.as_deref(),
            "caller_changed"
        );
        if self
            .store
            .blueprint_replay(
                caller.owner,
                caller.agent_session,
                operation,
                &review.plan.digest,
            )
            .await?
        {
            return Ok(());
        }
        let c = self.context(caller, &review.files).await?;
        ensure!(c.base == review.base as u64, "stale_base");
        let plan = compiler::recheck(&review.files, &c, &review.plan.digest)?;
        ensure!(
            !plan.requires_step_up || confirmation.is_some() && caller.agent_session.is_none(),
            "fresh_cardea_step_up_required"
        );
        let key = plan.impact.keys().next().context("empty impact")?;
        let candidate = compiler::validate(&review.files)?;
        let fields = &candidate.0[key].document["fields"];
        let (kind, id) = key.split_once('/').context("invalid identity")?;
        let expected_revision = i64::try_from(c.policy[key])?;
        let commit = crate::store::portolan::BlueprintCommit {
            confirmation,
            base: review.base,
            digest: &plan.digest,
        };
        match kind {
            "defaults" => {
                self.defaults_apply(
                    caller.defaults_hub.context("owner required")?,
                    super::defaults::DefaultsRequest {
                        id,
                        operation,
                        fields,
                        context: &c,
                        commit,
                    },
                )
                .await?
            }
            "routes" => {
                let ids: Vec<String> = serde_json::from_value(fields["agent_ids"].clone())?;
                self.store
                    .revise_route(
                        caller.owner,
                        crate::store::portolan::routes::Change {
                            id,
                            operation,
                            session: caller.agent_session,
                            expected: expected_revision,
                            pins: &c.policy,
                            pin_heads: fields["pin_heads"] == true,
                            selected: &ids,
                            overlay: fields
                                .get("overlay")
                                .cloned()
                                .map(serde_json::from_value)
                                .transpose()?,
                            privileged: plan.requires_step_up,
                            commit,
                        },
                    )
                    .await?;
            }
            "agents" => {
                let _order = caller.archive_fence(fields["delete"] == true).await?;
                self.store
                    .revise_agent_blueprint(
                        caller.owner,
                        crate::store::agents::AgentChange {
                            id,
                            expected: expected_revision,
                            fields,
                            defaults: c
                                .agent_defaults
                                .get(key)
                                .context("unresolved agent defaults")?,
                            operation,
                            session: caller.agent_session,
                            commit,
                            held: None,
                        },
                    )
                    .await?
            }
            "preferences" => {
                let change = PreferenceChange {
                    scope: id.replace('-', "_"),
                    expected_revision,
                    changes: fields.clone(),
                };
                self.commit_preference(caller, operation, &change, commit)
                    .await?;
            }
            "notifications" => {
                self.commit_notification(
                    caller,
                    id,
                    expected_revision,
                    fields,
                    operation,
                    &c,
                    &plan,
                    review,
                )
                .await?
            }
            kind if compiler::p10::is_p10_kind(kind) => {
                self.commit_p10_profile(
                    caller,
                    kind,
                    id,
                    expected_revision,
                    &candidate.0[key].document,
                    &c,
                    operation,
                    &plan,
                    commit,
                )
                .await?;
            }
            _ => anyhow::bail!("writer unavailable"),
        }
        if plan.requires_step_up {
            self.request_flush().await?;
        }
        Ok(())
    }
}

impl Mirror {
    #[allow(clippy::too_many_arguments)]
    async fn commit_notification(
        &self,
        caller: &Caller<'_>,
        id: &str,
        expected_revision: i64,
        fields: &serde_json::Value,
        operation: &str,
        c: &compiler::Context,
        plan: &compiler::Plan,
        review: &Review,
    ) -> Result<()> {
        let key = format!("notifications/{id}");
        self.store
            .revise_notification(
                caller.owner,
                &NotificationUpdate {
                    binding: id.into(),
                    generation: c.policy[&format!("{key}/generation")].try_into()?,
                    digest: plan.digest.clone(),
                    operation: operation.into(),
                    agent_session: caller.agent_session.map(String::from),
                    base: review.base,
                    expected_revision,
                    completed: fields["completed"].as_bool(),
                    needs_attention: fields["needs_attention"].as_bool(),
                    failed: fields["failed"].as_bool(),
                },
            )
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn commit_p10_profile(
        &self,
        caller: &Caller<'_>,
        kind: &str,
        slug: &str,
        expected_revision: i64,
        document: &serde_json::Value,
        context: &compiler::Context,
        operation: &str,
        plan: &compiler::Plan,
        commit: crate::store::portolan::BlueprintCommit<'_>,
    ) -> Result<()> {
        let p10_kind = crate::store::p10_management::P10ProfileKind::parse(kind)?;
        let fields = &document["fields"];
        let mut deps = Vec::new();
        for dep in document["dependencies"].as_array().into_iter().flatten() {
            let dep_ref = dep.as_str().context("invalid dependency ref")?;
            let (dep_kind_str, dep_slug) = dep_ref.split_once('/').context("invalid dependency")?;
            let dep_kind = crate::store::p10_management::P10ProfileKind::parse(dep_kind_str)?;
            let dep_rev = i64::try_from(
                *context
                    .policy
                    .get(dep_ref)
                    .context("missing dependency revision")?,
            )?;
            deps.push(crate::store::p10_management::P10ProfileDependency {
                kind: dep_kind,
                slug: dep_slug.to_owned(),
                revision: dep_rev,
            });
        }
        let payload_json = compiler::canonical(fields);
        let payload_digest =
            crate::store::p10_management::compute_profile_payload_digest(&payload_json, &deps)?;
        let actor_id = caller.agent_session.map_or_else(
            || format!("person:{}", caller.owner),
            |s| format!("agent:{s}"),
        );
        let outcome = self
            .store
            .p10_put_management_profile(
                &crate::store::p10_management::PutP10ManagementProfile {
                    owner_user_id: caller.owner.into(),
                    kind: p10_kind,
                    slug: slug.into(),
                    expected_revision,
                    payload_json,
                    dependencies: deps,
                    payload_digest,
                    archived: false,
                    actor_id,
                    operation_id: operation.into(),
                    agent_session: caller.agent_session.map(String::from),
                    portolan_base: Some(commit.base),
                    portolan_digest: Some(plan.digest.clone()),
                    privileged: plan.requires_step_up,
                    now_ms: chrono::Utc::now().timestamp_millis(),
                },
                Some(commit),
            )
            .await?;
        ensure!(
            !matches!(
                outcome,
                crate::store::p10_management::P10ProfileWriteOutcome::Conflict { .. }
            ),
            "stale_base"
        );
        Ok(())
    }

    async fn p10_profile_context(
        &self,
        caller: &Caller<'_>,
        key: &str,
        kind: &str,
        slug: &str,
        candidate: &compiler::Candidate,
        c: &mut compiler::Context,
    ) -> Result<()> {
        let p10_kind = crate::store::p10_management::P10ProfileKind::parse(kind)?;
        let ceilings = self.store.p10_authoritative_ceilings(caller.owner).await?;
        compiler::p10::record_ceiling_policy(&mut c.policy, &ceilings);
        let current = self
            .store
            .p10_get_management_profile(caller.owner, p10_kind, slug, None)
            .await?;
        let head_rev = current.as_ref().map_or(0, |r| r.revision);
        let prev_val: Option<serde_json::Value> = current
            .as_ref()
            .filter(|r| !r.archived)
            .map(|r| serde_json::from_str(&r.payload_json))
            .transpose()?;
        for dep in candidate.0[key].document["dependencies"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let dep_ref = dep.as_str().context("invalid dependency ref")?;
            let (dep_kind_str, dep_slug) = dep_ref.split_once('/').context("invalid dependency")?;
            let dep_kind = crate::store::p10_management::P10ProfileKind::parse(dep_kind_str)?;
            let dep_rec = self
                .store
                .p10_get_management_profile(caller.owner, dep_kind, dep_slug, None)
                .await?
                .filter(|r| !r.archived)
                .context("missing dependency")?;
            c.current.insert(dep_ref.to_owned(), dep_rec.payload_digest);
            c.policy
                .insert(dep_ref.to_owned(), dep_rec.revision.try_into()?);
        }
        let after_val = &candidate.0[key].document["fields"];
        let (before, after, bounds, incomparable) =
            compiler::p10::resolve_p10_effects(kind, prev_val.as_ref(), after_val, &ceilings)?;
        if incomparable {
            c.incomparable.insert(key.to_owned());
        }
        c.policy.insert(key.to_owned(), head_rev.try_into()?);
        c.resolved.insert(
            key.to_owned(),
            Resolution {
                revision: candidate.revision(key).unwrap(),
                before,
                after,
                bounds: Some(bounds),
                admissions: BTreeSet::new(),
            },
        );
        c.writable.insert(key.to_owned());
        Ok(())
    }

    async fn commit_preference(
        &self,
        caller: &Caller<'_>,
        operation: &str,
        change: &PreferenceChange,
        commit: crate::store::portolan::BlueprintCommit<'_>,
    ) -> Result<()> {
        if let Some(services) = caller.services {
            services
                .preferences(caller.owner, operation, change, commit)
                .await?;
        } else {
            ensure!(change.scope == "about", "owner preference service required");
            let result = self
                .store
                .update_preferences_as(
                    caller.owner,
                    operation,
                    change,
                    caller.agent_session,
                    Some(commit),
                )
                .await?;
            ensure!(
                matches!(result, PreferenceResult::Applied(_)),
                "preference conflict"
            );
        }
        Ok(())
    }
}

#[test]
fn reviewed_snapshot_keeps_omitted_resources_and_deletes_explicitly() {
    use serde_json::json;
    let original = |id| json!({"kind":"agents","id":id,"fields":{"name":"Name","tools":["read"]}});
    let docs = reviewed_documents(
        BTreeMap::from([
            ("agents/a".into(), original("a")),
            ("agents/b".into(), original("b")),
            ("agents/c".into(), original("c")),
        ]),
        &BTreeMap::from([
            (
                "agents/a".into(),
                json!({"action":"edit","changes":{"tools":{"after":[]}}}),
            ),
            ("agents/b".into(), json!({"action":"delete"})),
        ]),
    );
    assert_eq!(docs[0]["fields"], json!({"name":"Name","tools":[]}));
    assert_eq!(docs[1]["deleted"], true);
    assert_eq!(docs[2], original("c"));
}
