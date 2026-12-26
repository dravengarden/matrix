use super::reply::Reply;
use super::{
    contract::{Answer, Authority, Registry, Request},
    descriptor::Descriptor,
    rows::Key,
};
use crate::{actor_ledger::Ledger, digest::hex_sha256};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, time::Duration};

const LIMIT: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    actor_id: String,
    op_id: String,
    expected_version: u64,
    state: Reply,
    // The empty arrays are mandatory. No Pack effect can be proposed.
    #[serde(rename = "events")]
    _events: [(); 0],
    #[serde(rename = "effects")]
    _effects: [(); 0],
    #[serde(rename = "messages")]
    _messages: [(); 0],
    #[serde(rename = "objects")]
    _objects: [(); 0],
    #[serde(rename = "wakes")]
    _wakes: [(); 0],
    #[serde(rename = "resources")]
    _resources: [(); 0],
    #[serde(rename = "reservations")]
    _reservations: [(); 0],
}

impl Envelope {
    fn checked(bytes: &[u8], actor: &str, id: &str) -> Result<Value> {
        ensure!(bytes.len() <= LIMIT, "oversized reply");
        let Self {
            actor_id,
            op_id,
            expected_version,
            state,
            ..
        } = serde_json::from_slice(bytes)?;
        ensure!(
            actor_id == actor && op_id == id && expected_version == 0,
            "foreign reply"
        );
        Ok(state.0)
    }
}

impl Request<'_> {
    fn check(&self, caller: &impl Authority, scope: &str, key: Option<&str>) -> Result<()> {
        ensure!(
            !scope.is_empty()
                && caller.scope() == scope
                && caller.permits(self.component, self.operation, key),
            "operation denied"
        );
        Ok(())
    }

    fn command(&self, caller: &impl Authority, scope: &str, selects: bool) -> Result<Value> {
        let mut input = self
            .arguments
            .as_object()
            .context("expected arguments")?
            .clone();
        ensure!(
            !self.id.is_empty() && self.id.len() <= 256 && scope.len() <= 1024,
            "invalid identity"
        );
        for field in ["tag", "nowMs", "items"] {
            ensure!(!input.contains_key(field), "reserved field");
        }
        input.insert("tag".into(), json!(self.operation));
        input.insert("nowMs".into(), json!(self.now_ms));
        if selects {
            ensure!(
                self.allowed.len() <= 128 && self.current.is_none_or(|n| n < self.allowed.len()),
                "invalid choices"
            );
            let mut keys = BTreeSet::new();
            let mut items = Vec::new();
            for candidate in self.allowed {
                ensure!(
                    !candidate.key.is_empty()
                        && candidate.key.len() <= 256
                        && keys.insert(&candidate.key),
                    "invalid key"
                );
                self.check(caller, scope, Some(&candidate.key))?;
                items.push(candidate.facts.clone());
            }
            input.insert("items".into(), Value::Array(items));
        } else {
            ensure!(
                self.allowed.is_empty() && self.current.is_none(),
                "unexpected choices"
            );
        }
        Ok(Value::Object(input))
    }

    fn answer(
        &self,
        caller: &impl Authority,
        scope: &str,
        schema: &Descriptor,
        selects: bool,
        state: &Value,
    ) -> Result<Answer> {
        self.check(caller, scope, None)?;
        ensure!(schema.answer(state), "invalid answer");
        if !selects {
            return Ok(Answer::Data(state.clone()));
        }
        ensure!(
            state.as_object().is_some_and(|o| o.len() == 1),
            "invalid selection"
        );
        let choice = state.get("choice").context("missing selection")?;
        let index = if choice.is_null() {
            self.current
        } else {
            Some(usize::try_from(
                choice.as_u64().context("invalid position")?,
            )?)
        };
        let Some(index) = index else {
            return Ok(Answer::Choice(None));
        };
        let candidate = self.allowed.get(index).context("unknown position")?;
        self.check(caller, scope, Some(&candidate.key))?;
        Ok(Answer::Choice(Some(candidate.key.clone())))
    }
}

pub(super) async fn run<F, Fut>(
    registry: &Registry,
    ledger: &Ledger,
    caller: &impl Authority,
    request: Request<'_>,
    execute: F,
) -> Result<Answer>
where
    F: FnOnce(Value) -> Fut,
    Fut: Future<Output = Result<Option<Vec<u8>>>>,
{
    let scope = caller.scope().to_owned();
    request.check(caller, &scope, None)?;
    let schema = registry
        .components
        .get(request.component)
        .context("unknown component")?;
    let command = schema
        .operations
        .get(request.operation)
        .context("unknown operation")?;
    let selects = schema.selects(command);
    let input = request.command(caller, &scope, selects)?;
    ensure!(schema.fits(command, &input), "invalid command");
    let keys: Vec<_> = request
        .allowed
        .iter()
        .map(|item| item.key.as_str())
        .collect();
    let id = hex_sha256(&serde_json::to_vec(&(
        &scope,
        request.component,
        request.id,
    ))?);
    let digest = hex_sha256(&serde_json::to_vec(&(&input, keys, request.current))?);
    let key = Key { id, digest };
    let binding = hex_sha256(&serde_json::to_vec(&(
        &key.id,
        &key.digest,
        &schema.fingerprint,
    ))?);
    let actor = format!("{}{binding}", schema.prefix);
    let wire = json!({
        "snapshot": {"actorId": actor, "version": 0, "state": null},
        "op_id": key.id, "input": input
    });
    ensure!(serde_json::to_vec(&wire)?.len() <= LIMIT, "oversized turn");
    let validate = |state: &Value| request.answer(caller, &scope, schema, selects, state);
    let reader = ledger.clone();
    let (key, saved) = tokio::task::spawn_blocking(move || {
        let saved = key.read(&reader);
        (key, saved)
    })
    .await?;
    if let Some(saved) = saved? {
        return validate(&saved);
    }
    request.check(caller, &scope, None)?;
    for candidate in request.allowed {
        request.check(caller, &scope, Some(&candidate.key))?;
    }
    let result = tokio::time::timeout(Duration::from_secs(10), execute(wire)).await??;
    let state = match result {
        Some(bytes) => Envelope::checked(&bytes, &actor, &key.id)?,
        None if selects => json!({"choice": null}),
        None => anyhow::bail!("operation unavailable"),
    };
    validate(&state)?;
    // A concurrent request can have won, or authority changed while waiting.
    // Only return the durable winner, checked against current rights.
    validate(&key.commit(ledger, state).await?)
}
