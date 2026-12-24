//! Turn facts have one aggregate write counter and a single model. Keep the
//! optional per-model evidence in the existing 30-day cache event journal,
//! found by the complete fact key, without touching the transcript or schema.
mod limits;
mod pricing;
#[cfg(test)]
mod tests;

use crate::store::{
    StorageBackend, Store,
    eval_facts::{EvalLedger, read_ledger},
    observed_sql as sql,
};
use anyhow::Result;
use futures::TryStreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;

const DAY: i64 = 86_400_000;

#[derive(Serialize, Deserialize, Debug)]
struct ModelRow {
    model: String,
    input: u64,
    read: u64,
    output: u64,
    write_5m: Option<u64>,
    write_1h: Option<u64>,
}

impl ModelRow {
    fn into_acp(self) -> Value {
        let mut counts = json!({
            "inputTokens": self.input,
            "outputTokens": self.output,
            "cachedInputTokens": self.read,
        });
        if let Some(short) = self.write_5m {
            counts["cache_write_5m_tokens"] = json!(short);
        }
        if let Some(long) = self.write_1h {
            counts["cache_write_1h_tokens"] = json!(long);
        }
        json!({"model": self.model, "token_count": counts})
    }

    fn parse(row: &Value) -> Option<Self> {
        let model = row["model"].as_str()?;
        if model.is_empty()
            || model.len() > 160
            || !model
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-:/".contains(&c))
        {
            return None;
        }
        let counts = &row["token_count"];
        let optional = |key: &str| match counts.get(key) {
            None => Some(None),
            Some(v) => v.as_u64().map(Some),
        };
        let input = counts["inputTokens"].as_u64()?;
        let output = counts["outputTokens"].as_u64()?;
        let read = optional("cachedInputTokens")?.or(optional("cachedReadTokens")?)?;
        if read > input
            || optional("totalTokens")?.is_some_and(|n| input.checked_add(output) != Some(n))
        {
            return None;
        }
        Some(Self {
            model: model.into(),
            input,
            read,
            output,
            write_5m: optional("cache_write_5m_tokens")?,
            write_1h: optional("cache_write_1h_tokens")?,
        })
    }
}

#[derive(sqlx::FromRow)]
struct Fact {
    at_ms: i64,
    agent_id: Option<String>,
    model: Option<String>,
    input: Option<i64>,
    output: Option<i64>,
    cached: Option<i64>,
    writes: Option<i64>,
    session_id: String,
    /// The key of its evidence in that session.
    event_id: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Evidence {
    models: Option<Vec<ModelRow>>,
    rate_limit: Option<limits::Snapshot>,
}

impl Evidence {
    fn parse(provider: &str, quota: &Value) -> Option<Self> {
        let models = quota["model_usage"]
            .as_array()
            .filter(|rows| (1..=32).contains(&rows.len()))
            .and_then(|rows| rows.iter().map(ModelRow::parse).collect::<Option<Vec<_>>>());
        let rate_limit = limits::Snapshot::parse(provider, &quota["rate_limit"]);
        if models.is_none() && rate_limit.is_none() {
            return None;
        }
        Some(Self { models, rate_limit })
    }
}

impl super::Capture {
    /// A transient worker update. Reconstruct only the supported counters
    /// and response headers. Never relay a provider's raw metadata or errors.
    #[must_use]
    pub fn passive_update(provider: &str, quota: &Value) -> Option<Value> {
        if !matches!(
            provider,
            "matrix-pi-anthropic" | "matrix-pi-openai" | "matrix-pi-gemini"
        ) {
            return None;
        }
        let evidence = Evidence::parse(provider, quota)?;
        let mut clean = json!({});
        if let Some(limit) = evidence.rate_limit {
            clean["rate_limit"] = json!(limit);
        }
        if let Some(models) = evidence.models {
            clean["model_usage"] =
                Value::Array(models.into_iter().map(ModelRow::into_acp).collect());
        }
        Some(json!({"sessionUpdate":"usage_update","_meta":{"quota":clean}}))
    }
}

impl Store {
    /// Attribute only to the committed turn. Neither ACP nor the current
    /// account picker can override a turn's historical binding.
    pub async fn capture_passive_quota(
        &self,
        session: &str,
        seq: u64,
        quota: &Value,
    ) -> Result<()> {
        let query = "SELECT owner_user_id,provider,provider_account_id,session_created_at_ms,occurred_at_ms,COALESCE(agent_no,1)
            FROM turn_cache_facts WHERE session_id=$1 AND turn_end_seq=$2 AND owner_user_id IS NOT NULL
            AND provider IN ('matrix-pi-anthropic','matrix-pi-openai','matrix-pi-gemini') LIMIT 2";
        macro_rules! read {
            ($pool:expr) => {
                sql::query_as::<_, (String, String, String, i64, i64, i32)>(query)
                    .bind(session)
                    .bind(i64::try_from(seq)?)
                    .fetch_all(&$pool)
                    .await?
            };
        }
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => read!(db.pool),
            StorageBackend::Sqlite(db) => read!(db.pool),
        };
        let [(owner, provider, account, created, at, agent)] = rows.as_slice() else {
            return Ok(());
        };
        let Some(evidence) = Evidence::parse(provider, quota) else {
            return Ok(());
        };
        let binding = super::Binding {
            session: session.into(),
            agent_no: *agent,
            owner: owner.clone(),
            provider: provider.clone(),
            account: account.clone(),
            native: None,
            context: None,
        };
        let event = binding.event(
            &format!("pi:{created}:{seq}"),
            "request_observed",
            *at,
            &serde_json::to_value(evidence)?,
        );
        super::capture_observation(self, event).await
    }

    pub async fn passive_usage(
        &self,
        owner: &str,
        provider: &str,
        account: &str,
        now: i64,
    ) -> Result<Value> {
        let mut report = self
            .identity_usage(owner, &[(provider, account)], now)
            .await?;
        let mut result = report["all"].take();
        result["source"] = json!("passive_observed");
        result["rate_limit"] = report["credentials"][account]["rate_limit"].take();
        result["last_429"] = report["credentials"][account]["last_429"].take();
        Ok(result)
    }

    /// The evidence of this account, by session and event. It is not in the
    /// database of the turns, so nothing can join them.
    async fn passive_evidence(
        &self,
        owner: &str,
        provider: &str,
        account: &str,
    ) -> Result<HashMap<(String, String), String>> {
        let rows: Vec<(String, String, String)> =
            read_ledger!(self.cache_events().await?, |pool| {
                sql::query_as(
                    "SELECT session_id,event_id,payload FROM session_cache_events
                     WHERE owner_user_id=$1 AND provider=$2 AND account_id=$3
                     AND kind='request_observed' AND event_id LIKE 'pi:%'",
                )
                .bind(owner)
                .bind(provider)
                .bind(account)
                .fetch_all(pool)
                .await
            })?;
        Ok(rows
            .into_iter()
            .map(|(session, event, payload)| ((session, event), payload))
            .collect())
    }

    /// Both sides have a unique key on the complete turn/event incarnation.
    /// A set of exact bindings keeps each fact in exactly one scan.
    pub async fn identity_usage(
        &self,
        owner: &str,
        credentials: &[(&str, &str)],
        now: i64,
    ) -> Result<Value> {
        let mut windows = Windows::default();
        let mut agents = std::collections::BTreeMap::<String, Windows>::new();
        let mut unattributed = Windows::default();
        let mut readings = std::collections::BTreeMap::<&str, limits::Latest>::new();
        for (provider, account) in credentials
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
        {
            let query = "SELECT CASE WHEN f.agent_revision>0 THEN f.agent_id END AS agent_id,f.occurred_at_ms AS at_ms,f.model,f.inclusive_input_tokens AS input,
            f.output_tokens AS output,f.cached_read_tokens AS cached,f.cache_write_tokens AS writes,
            f.session_id,'pi:' || CAST(f.session_created_at_ms AS TEXT) || ':' || CAST(f.turn_end_seq AS TEXT) AS event_id
            FROM turn_cache_facts f
            WHERE f.owner_user_id=$1 AND f.provider=$2 AND f.provider_account_id=$3
            AND f.occurred_at_ms BETWEEN $4 AND $5";

            let mut evidence = self.passive_evidence(owner, provider, account).await?;
            let limits = readings.entry(account).or_default();
            macro_rules! scan {
                ($pool:expr) => {{
                    let mut stream = sql::query_as::<_, Fact>(query)
                        .bind(owner)
                        .bind(provider)
                        .bind(account)
                        .bind(now - 30 * DAY)
                        .bind(now)
                        .fetch(&$pool);
                    while let Some(row) = stream.try_next().await? {
                        let key = (row.session_id.clone(), row.event_id.clone());
                        let evidence = evidence
                            .remove(&key)
                            .map(|payload| serde_json::from_str::<Evidence>(&payload))
                            .transpose()?
                            .unwrap_or_default();
                        if let Some(limit) = evidence.rate_limit {
                            limits.observe(limit);
                        }
                        let turn = Turn::from_fact(provider, &row, evidence.models);
                        // A model error may carry limits alone. It supplies no
                        // observed tokens and must not erase a measured window.
                        if turn.input.is_none() && turn.output.is_none() {
                            continue;
                        }
                        windows.add(&turn, row.at_ms, now);
                        match row.agent_id {
                            Some(id) => agents.entry(id).or_default().add(&turn, row.at_ms, now),
                            None => unattributed.add(&turn, row.at_ms, now),
                        }
                    }
                }};
            }
            match &self.backend {
                StorageBackend::Postgres(db) => scan!(db.pool),
                StorageBackend::Sqlite(db) => scan!(db.pool),
            }
        }
        let readings = readings
            .into_iter()
            .map(|(id, limits)| {
                (
                    id.to_owned(),
                    json!({"rate_limit":limits.latest,"last_429":limits.retry}),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        let by_agent = agents
            .into_iter()
            .map(|(id, w)| (id, w.value()))
            .collect::<serde_json::Map<_, _>>();
        Ok(
            json!({"all":windows.value(),"agents":by_agent,"unattributed":unattributed.value(),"credentials":readings}),
        )
    }
}

#[derive(Default)]
struct Windows([Totals; 3]);
impl Windows {
    fn add(&mut self, turn: &Turn, at: i64, now: i64) {
        for (window, start) in
            self.0
                .iter_mut()
                .zip([now - now.rem_euclid(DAY), now - 7 * DAY, now - 30 * DAY])
        {
            if at >= start {
                window.add(turn);
            }
        }
    }
    fn value(self) -> Value {
        let [today, week, month] = self.0.map(Totals::value);
        json!({"today":today,"days_7":week,"days_30":month})
    }
}

#[derive(Default)]
struct Turn {
    input: Option<u64>,
    output: Option<u64>,
    read: Option<u64>,
    fresh: Option<u64>,
    write: Option<u64>,
    short: Option<u64>,
    long: Option<u64>,
    cost: Option<u128>,
}

impl Turn {
    fn from_fact(provider: &str, fact: &Fact, models: Option<Vec<ModelRow>>) -> Self {
        let count = |v: Option<i64>| v.and_then(|n| u64::try_from(n).ok());
        let mut turn = Self {
            input: count(fact.input),
            output: count(fact.output),
            read: count(fact.cached),
            write: count(fact.writes),
            ..Default::default()
        };
        turn.fresh = turn.uncached();
        let rows = if let Some(rows) = models {
            rows
        } else {
            let (Some(input), Some(read), Some(output), Some(model)) =
                (turn.input, turn.read, turn.output, fact.model.as_ref())
            else {
                return turn;
            };
            vec![ModelRow {
                model: model.clone(),
                input,
                read,
                output,
                write_5m: None,
                write_1h: None,
            }]
        };
        let sum = |field: fn(&ModelRow) -> Option<u64>| {
            rows.iter()
                .try_fold(0u64, |s, row| s.checked_add(field(row)?))
        };
        let counts = [
            sum(|r| Some(r.input)),
            sum(|r| Some(r.read)),
            sum(|r| Some(r.output)),
        ];
        if counts
            .iter()
            .zip([turn.input, turn.read, turn.output])
            .any(|(n, reported)| n.is_none() || (reported.is_some() && *n != reported))
        {
            return turn;
        }
        [turn.input, turn.read, turn.output] = counts;
        turn.short = sum(|r| r.write_5m);
        turn.long = sum(|r| r.write_1h);
        let split = turn
            .short
            .zip(turn.long)
            .and_then(|(s, l)| s.checked_add(l));
        turn.write = turn.write.or(split);
        turn.fresh = turn.uncached();
        if turn.write != split
            && !(turn.write == Some(0)
                && turn.short.unwrap_or(0) == 0
                && turn.long.unwrap_or(0) == 0)
        {
            return turn;
        }
        if turn.fresh.is_some() {
            turn.cost = rows.iter().try_fold(0u128, |total, row| {
                total.checked_add(pricing::estimate(provider, fact.at_ms, row)?)
            });
        }
        turn
    }

    fn uncached(&self) -> Option<u64> {
        self.input?
            .checked_sub(self.read?)?
            .checked_sub(self.write?)
    }
}

#[derive(Default)]
struct Totals {
    turns: u64,
    counts: [u128; 7],
    unknown: [bool; 7],
    cost: u128,
    unpriced: bool,
}

impl Totals {
    fn add(&mut self, turn: &Turn) {
        self.turns += 1;
        for (i, value) in [
            turn.input,
            turn.read,
            turn.fresh,
            turn.write,
            turn.short,
            turn.long,
            turn.output,
        ]
        .into_iter()
        .enumerate()
        {
            self.unknown[i] |= value.is_none();
            self.counts[i] += u128::from(value.unwrap_or(0));
        }
        self.unpriced |= turn.cost.is_none();
        self.cost += turn.cost.unwrap_or(0);
    }

    // Only the display ratio and USD estimate use floating point. Keep
    // integer precision for token totals and all intermediate price sums.
    fn value(self) -> Value {
        let mut result = json!({"turns":self.turns});
        for (i, key) in [
            "input",
            "cached_read",
            "uncached_input",
            "cache_write",
            "write_5m",
            "write_1h",
            "output",
        ]
        .iter()
        .enumerate()
        {
            if !self.unknown[i] && self.turns > 0 && self.counts[i] <= 9_007_199_254_740_991 {
                result[*key] = json!(self.counts[i]);
            }
        }
        if let (Some(input), Some(read)) =
            (result["input"].as_f64(), result["cached_read"].as_f64())
            && input > 0.0
        {
            result["cache_share_pct"] = json!(100.0 * read / input);
        }
        if !self.unpriced
            && self.turns > 0
            && let Some(cost) = serde_json::Number::from_u128(self.cost).and_then(|n| n.as_f64())
        {
            result["estimated_usd"] = json!(cost / 1e12);
        }
        result
    }
}
