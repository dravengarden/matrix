use std::collections::BTreeMap;

use anyhow::Result;
use serde_json::{Value, json};

use crate::store::session_dimensions::{AgentDimensions, SessionDimensions};
use crate::store::turn_cache_facts::extract_session_model;

use super::super::super::{EvalDigestKind, EvalEnvelope};
use super::super::hmac_key;
use super::Store;

struct SessionContext {
    session: SessionDimensions,
    /// Unless the binding of the agent says more.
    origin: &'static str,
}

impl Store {
    /// With no agent hint this returns just the active agent. Transcript
    /// projection loads every segment's agent in one query instead.
    pub async fn eval_session_envelope(
        &self,
        session_id: &str,
        agent_no: Option<i32>,
    ) -> Result<EvalEnvelope> {
        let key = self.eval_user_text_hmac_key().await?;
        let mut contexts = self
            .eval_agent_envelopes(session_id, agent_no, false, &key)
            .await?;
        Ok(contexts.pop_first().map_or_else(
            || EvalEnvelope {
                session_id: Some(session_id.to_owned()),
                ..Default::default()
            },
            |(_, envelope)| envelope,
        ))
    }

    pub(super) async fn eval_agent_envelopes(
        &self,
        session_id: &str,
        agent_no: Option<i32>,
        all: bool,
        key: &[u8; 32],
    ) -> Result<BTreeMap<i32, EvalEnvelope>> {
        let Some(session) = self.eval_session_context(session_id).await? else {
            return Ok(BTreeMap::new());
        };
        let agents = self.agent_dimensions(session_id, agent_no, all).await?;
        let mut envelopes = BTreeMap::new();
        for agent in agents {
            let envelope = session.agent_envelope(self, &agent, key).await?;
            envelopes.insert(agent.agent_no, envelope);
        }
        Ok(envelopes)
    }

    async fn eval_session_context(&self, session_id: &str) -> Result<Option<SessionContext>> {
        let Some(session) = self.session_dimensions(session_id).await? else {
            return Ok(None);
        };
        let origin = if session.system {
            "system"
        } else if self.session_is_called(session_id).await?
            || self.session_is_subagent(session_id).await?
            || self.session_is_workflow_agent(session_id).await?
            || self.session_has_creator(session_id).await?
        {
            "managed_child"
        } else {
            "interactive"
        };
        Ok(Some(SessionContext { session, origin }))
    }
}

impl SessionContext {
    async fn agent_envelope(
        &self,
        store: &Store,
        agent: &AgentDimensions,
        key: &[u8; 32],
    ) -> Result<EvalEnvelope> {
        let session = &self.session;
        let binding = agent
            .execution_binding
            .as_ref()
            .map(|raw| crate::execution_environment::ExecutionBinding::from_record(raw.clone()));
        let (mode, target) = execution_location(binding.as_ref(), &session.machine_id);
        let inventory = if target == session.machine_id {
            session.inventory.clone()
        } else {
            store.machine_inventory(&target).await?
        };
        let release = json!({
            "controller": env!("CARGO_PKG_VERSION"),
            "machine_components": component_versions(&inventory),
            "provider_version": agent.provider_version,
            "provider_generation_digest": agent.provider_generation_digest,
        });
        let config = config_dimensions(&agent.config_preferences);
        let model = agent
            .active
            .then(|| {
                extract_session_model(
                    session.last_usage.as_ref(),
                    Some(&agent.config_preferences),
                    session.config_options.as_ref(),
                )
            })
            .flatten();
        let origin = if self.origin == "system" {
            "system"
        } else if binding
            .as_ref()
            .is_some_and(|binding| binding.automation_run().is_some())
        {
            "automation"
        } else if binding
            .as_ref()
            .is_some_and(|binding| binding.managed().is_some())
        {
            "managed_child"
        } else {
            self.origin
        };
        Ok(EvalEnvelope {
            session_id: Some(session.id.clone()),
            session_created_at_ms: Some(session.created_ms).filter(|time| *time > 0),
            owner_user_id: session.owner_user_id.clone(),
            agent_no: Some(agent.agent_no),
            session_origin: Some(origin.to_owned()),
            provider: Some(agent.provider.clone()),
            provider_version: nonempty(&agent.provider_version),
            model,
            effort: ["reasoning_effort", "effort"]
                .into_iter()
                .find_map(|name| agent.config_preferences[name].as_str().and_then(nonempty)),
            account_id: nonempty(&agent.provider_account_id),
            machine_id: Some(session.machine_id.clone()),
            execution_mode: mode.map(str::to_owned),
            workspace_key: session
                .workspace_id
                .as_deref()
                .map(|id| hmac_key(key, id.as_bytes())),
            release_set_digest: Some(
                store
                    .intern_eval_digest(EvalDigestKind::ReleaseSet, &release)
                    .await?,
            ),
            config_digest: Some(
                store
                    .intern_eval_digest(EvalDigestKind::Config, &config)
                    .await?,
            ),
            ..Default::default()
        })
    }
}

fn nonempty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

fn execution_location(
    binding: Option<&crate::execution_environment::ExecutionBinding>,
    machine: &str,
) -> (Option<&'static str>, String) {
    let Some(binding) = binding else {
        return (Some("native"), machine.to_owned());
    };
    if let Ok(remote) = binding.decode() {
        let mode = if remote.runtime.machine_id == remote.environment.machine_id {
            "remote"
        } else {
            "split"
        };
        (Some(mode), remote.environment.machine_id)
    } else if let Some(child) = binding.managed_child() {
        (Some("native"), child.machine_id)
    } else if let Some(run) = binding.automation_run() {
        let mode = if run.execution_machine_id == run.runtime_machine_id {
            "remote"
        } else {
            "split"
        };
        (Some(mode), run.execution_machine_id)
    } else {
        (None, machine.to_owned())
    }
}

fn config_dimensions(preferences: &Value) -> Value {
    Value::Object(
        [
            ("mcp_profile", "cowboy_mcp_profile"),
            ("mcp_surface", "mcp_surface"),
            ("skills_catalog_digest", "skills_catalog_digest"),
            ("capability_policy_digest", "capability_policy_digest"),
        ]
        .into_iter()
        .filter_map(|(name, key)| {
            preferences
                .get(key)
                .and_then(Value::as_str)
                .map(|value| (name.to_owned(), json!(value)))
        })
        .collect(),
    )
}

pub fn component_versions(inventory: &Value) -> BTreeMap<String, String> {
    inventory["components"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some((
                item["id"].as_str()?.to_owned(),
                item["version"].as_str()?.to_owned(),
            ))
        })
        .filter(|(_, value)| !value.is_empty())
        .collect()
}
