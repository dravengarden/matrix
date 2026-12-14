//! Conservative changes to existing owner-approved defaults. Rebinding a
//! budget to a different tools document requires the normal owner editor.
use super::*;
use crate::portolan::authority::Effects;
use crate::{core::Hub, managed_calls::canonical_digest, store::portolan::defaults};
use compiler::Resolution;
use serde_json::Value;
pub(super) struct Group {
    pub values: [Value; 3],
    pub before: Effects,
    pub after: Effects,
}
fn effects(tools: &Value, effort: &Value, budget: &Value) -> Result<Effects> {
    let mut out = Effects::default();
    for path in [
        "/memory/tools",
        "/memory/recall",
        "/calls/enabled",
        "/calls/images",
        "/calls/self_images",
    ] {
        if tools
            .pointer(path)
            .and_then(Value::as_bool)
            .context("unknown tool switch")?
        {
            out.choices.insert(path.into());
        }
    }
    for provider in ["claude_effort", "gpt_effort"] {
        match effort[provider].as_str() {
            Some("standard") => (),
            Some("max") => {
                out.choices.insert(provider.into());
            }
            _ => anyhow::bail!("unknown review default"),
        }
    }
    let limit = tools
        .pointer("/calls/max_concurrent")
        .and_then(Value::as_u64)
        .context("unknown concurrency")?;
    let turn = budget["max_per_turn"].as_u64().context("unknown budget")?;
    ensure!(
        (1..=16).contains(&limit) && (1..=256).contains(&turn),
        "invalid default limit"
    );
    out.limits.insert("concurrency".into(), limit);
    out.limits.insert("turn".into(), turn);
    Ok(out)
}
fn values(hub: &Hub, id: &str, fields: &Value) -> Result<Group> {
    let state = hub.settings_snapshot();
    let [mut tools, mut effort, mut budget] = defaults::effective(
        id,
        defaults::keys(id).map(|k| state.get(&k).cloned().unwrap_or_default()),
    )?;
    ensure!(
        budget["document"] == canonical_digest(&tools),
        "unbound budget"
    );
    let before = effects(&tools, &effort, &budget)?;
    if let Some(review) = fields.get("review_effort") {
        for (key, value) in review.as_object().context("unresolved review reset")? {
            effort[key] = value.clone();
        }
    }
    if let Some(switches) = fields.get("agent_tools") {
        for (k, v) in switches
            .as_object()
            .context("reset requires owner editor")?
        {
            let path = match k.as_str() {
                "memory_tools" => "/memory/tools".into(),
                "memory_recall" => "/memory/recall".into(),
                _ => format!("/calls/{k}"),
            };
            *tools.pointer_mut(&path).context("unknown switch")? = v.clone();
        }
    }
    if let Some(limit) = fields.get("turn_budget") {
        budget["max_per_turn"] = limit.clone();
    }
    budget["document"] = canonical_digest(&tools).into();
    let after = effects(&tools, &effort, &budget)?;
    Ok(Group {
        values: [tools, effort, budget],
        before,
        after,
    })
}
impl Mirror {
    pub(super) async fn defaults_context(
        &self,
        hub: &Hub,
        key: &str,
        id: &str,
        candidate: &compiler::Candidate,
        c: &mut compiler::Context,
    ) -> Result<()> {
        let revisions = self.store.defaults_revisions(id).await?;
        for (slot, rev) in revisions.into_iter().enumerate() {
            c.policy.insert(format!("{key}/{slot}"), rev.try_into()?);
        }
        c.policy.insert(key.into(), revisions[0].try_into()?);
        let group = values(hub, id, &candidate.0[key].document["fields"])?;
        let [tools, effort, budget] =
            defaults::effective(id, std::array::from_fn(|_| Value::Null))?;
        let ceiling = effects(&tools, &effort, &budget)?;
        let allowed = if group.after.choices.is_subset(&group.before.choices)
            && group
                .after
                .limits
                .iter()
                .all(|(k, v)| group.before.limits.get(k).is_some_and(|old| v <= old))
        {
            group.before.clone()
        } else {
            ceiling
        };
        c.resolved.insert(
            key.into(),
            Resolution {
                revision: candidate.revision(key).unwrap(),
                bounds: Some(std::array::from_fn(|_| allowed.clone())),
                admissions: Default::default(),
                before: group.before,
                after: group.after,
            },
        );
        c.writable.insert(key.into());
        Ok(())
    }
    pub(super) async fn defaults_apply(
        &self,
        hub: &Hub,
        request: DefaultsRequest<'_>,
    ) -> Result<()> {
        let mut expected = [0; 3];
        for (slot, rev) in expected.iter_mut().enumerate() {
            *rev =
                i64::try_from(request.context.policy[&format!("defaults/{}/{slot}", request.id)])?;
        }
        let group = values(hub, request.id, request.fields)?;
        self.store
            .revise_defaults(
                defaults::Defaults {
                    agent: request.id,
                    owner: &request.context.owner,
                    operation: request.operation,
                    expected,
                    values: group.values,
                    commit: Some(request.commit),
                },
                |entries| hub.with_settings_mut(|settings| settings.extend(entries)),
            )
            .await
    }
}
pub(super) struct DefaultsRequest<'a> {
    pub id: &'a str,
    pub operation: &'a str,
    pub fields: &'a Value,
    pub context: &'a compiler::Context,
    pub commit: crate::store::portolan::BlueprintCommit<'a>,
}
