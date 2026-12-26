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
const SELECTION_TIMEOUT: Duration = Duration::from_millis(250);
const QUERY_TIMEOUT: Duration = Duration::from_secs(10);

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

    // Only proposal errors may trigger fallback. Keep authority checks out
    // of this decoder, including checks of a valid but now forbidden choice.
    fn decode(&self, schema: &Descriptor, selects: bool, state: &Value) -> Result<Answer> {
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
        self.choice(index)
    }

    fn choice(&self, index: Option<usize>) -> Result<Answer> {
        let Some(index) = index else {
            return Ok(Answer::Choice(None));
        };
        let candidate = self.allowed.get(index).context("unknown position")?;
        Ok(Answer::Choice(Some(candidate.key.clone())))
    }

    fn authorize(&self, caller: &impl Authority, scope: &str, answer: Answer) -> Result<Answer> {
        self.check(caller, scope, None)?;
        if let Answer::Choice(Some(key)) = &answer {
            self.check(caller, scope, Some(key))?;
        }
        Ok(answer)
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
    let decode = |state: &Value| request.decode(schema, selects, state);
    let authorize = |answer| request.authorize(caller, &scope, answer);
    if let Some(saved) = key.read(ledger).await? {
        return authorize(decode(&saved)?);
    }
    request.check(caller, &scope, None)?;
    for candidate in request.allowed {
        request.check(caller, &scope, Some(&candidate.key))?;
    }
    let limit = if selects {
        SELECTION_TIMEOUT
    } else {
        QUERY_TIMEOUT
    };
    let result = tokio::time::timeout(limit, execute(wire)).await;
    let proposal = match result {
        Err(error) => Err(("timeout", anyhow::Error::from(error))),
        Ok(Err(error)) => Err(("transport", error)),
        Ok(Ok(None)) => Err(("absent", anyhow::anyhow!("operation unavailable"))),
        Ok(Ok(Some(bytes))) => Envelope::checked(&bytes, &actor, &key.id)
            .and_then(|state| Ok((decode(&state)?, state)))
            .map_err(|error| ("invalid_reply", error)),
    };
    let (answer, state) = match proposal {
        Ok(valid) => valid,
        Err((_, error)) if !selects => return Err(error),
        Err((reason, _)) => {
            // A conflicting request or a durable winner can have arrived
            // while the Pack was running. Ledger failures must propagate.
            if let Some(saved) = key.read(ledger).await? {
                return authorize(decode(&saved)?);
            }
            let current = authorize(request.choice(request.current)?)?;
            tracing::warn!(
                reason,
                "Pack selection unavailable, retaining current choice"
            );
            return Ok(current);
        }
    };
    authorize(answer)?;
    // A concurrent request can have won, or authority changed while waiting.
    authorize(decode(&key.commit(ledger, state).await?)?)
}
