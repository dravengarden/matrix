//! Pure mapping of durable event pages to facts. Keep text, tool output and
//! provider payloads out of the resulting facts.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::Result;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::agent_model::{PEER_NOTICE_PREFIX, TurnUsage, is_tracked_notice_cmid};
use crate::context_rollover::{AGENT_SWITCH_UPDATE, CLEAR_UPDATE};
use crate::store::turn_cache_facts::normalize_turn_usage_for_provider;

use super::{DimSpec, EvalEnvelope, EvalFact, EvalLane, EvalSessionKey, Family};

#[path = "../eval_sources/mod.rs"]
pub mod sources;

#[cfg(test)]
#[path = "../eval_sources/events_map_tests.rs"]
mod tests;

#[derive(sqlx::FromRow)]
pub(super) struct EventRow {
    pub seq: i64,
    pub at_ms: i64,
    pub payload: Option<Value>,
}

#[derive(sqlx::FromRow)]
pub(super) struct TurnRow {
    pub seq: i64,
    pub provider: Option<String>,
    pub provider_version: Option<String>,
    pub provider_account_id: Option<String>,
    pub model: Option<String>,
    pub prompt_origin: Option<String>,
    pub idle_gap_ms: Option<i64>,
    pub renewed: Option<bool>,
    pub compacted: Option<bool>,
    pub resume_cause: Option<String>,
    pub input: Option<i64>,
    pub uncached_input: Option<i64>,
    pub cache_read: Option<i64>,
    pub cache_write: Option<i64>,
    pub output: Option<i64>,
    pub reasoning: Option<i64>,
}

pub(super) struct EventMapper<'a> {
    session: &'a EvalSessionKey,
    hmac: &'a [u8; 32],
    envelopes: &'a BTreeMap<i32, EvalEnvelope>,
    segments: &'a [(i64, i32)],
    keys: HashSet<String>,
    previous: Option<(i64, bool)>,
    pending: PendingTurn,
}

#[derive(Default)]
struct PendingTurn {
    start_ms: Option<i64>,
    user: Option<UserRun>,
    user_runs: Vec<UserRun>,
    tools: Vec<Tool>,
    tool_index: HashMap<String, usize>,
}

struct UserRun {
    seq: i64,
    at_ms: i64,
    id: Option<String>,
    text: String,
}

struct Tool {
    id: String,
    seq: i64,
    at_ms: i64,
    end_ms: Option<i64>,
    name: String,
    kind: String,
    status: String,
    response_bytes: Option<i64>,
}

impl<'a> EventMapper<'a> {
    pub(super) fn new(
        session: &'a EvalSessionKey,
        hmac: &'a [u8; 32],
        envelopes: &'a BTreeMap<i32, EvalEnvelope>,
        segments: &'a [(i64, i32)],
        keys: HashSet<String>,
        previous: Option<(i64, bool)>,
    ) -> Self {
        Self {
            session,
            hmac,
            envelopes,
            segments,
            keys,
            previous,
            pending: PendingTurn::default(),
        }
    }

    pub(super) fn push(
        &mut self,
        event: &EventRow,
        cache: Option<&TurnRow>,
    ) -> Result<Vec<EvalFact>> {
        let payload = event.payload.as_ref().unwrap_or(&Value::Null);
        let update = &payload["update"];
        let kind = update["sessionUpdate"].as_str();
        if kind == Some("user_message_chunk") {
            self.pending.start_ms.get_or_insert(event.at_ms);
            let cmid = payload["cmid"].as_str();
            if cmid
                .is_some_and(|id| is_tracked_notice_cmid(id) || id.starts_with(PEER_NOTICE_PREFIX))
            {
                self.pending.finish_user();
            } else {
                self.pending.user_chunk(event, update, cmid);
            }
            return Ok(Vec::new());
        }
        self.pending.finish_user();
        match kind {
            Some("tool_call" | "tool_call_update") => self.pending.tool_update(event, update),
            Some(CLEAR_UPDATE | AGENT_SWITCH_UPDATE) => {
                self.previous = None;
                self.pending = PendingTurn::default();
            }
            _ => {}
        }
        if payload["kind"] == "turn_end" {
            return self.finish(event, payload, cache);
        }
        Ok(Vec::new())
    }

    fn envelope(&self, seq: i64, turn_seq: i64) -> EvalEnvelope {
        let agent_no = self
            .segments
            .partition_point(|(start_seq, _)| *start_seq <= seq)
            .checked_sub(1)
            .map_or(1, |index| self.segments[index].1);
        let mut envelope = self.envelopes.get(&agent_no).cloned().unwrap_or_default();
        envelope.session_id = Some(self.session.session_id.clone());
        envelope.session_created_at_ms = Some(self.session.session_created_at_ms);
        envelope.agent_no = Some(agent_no);
        envelope.turn_seq = Some(turn_seq);
        envelope
    }

    fn finish(
        &mut self,
        row: &EventRow,
        end: &Value,
        cache: Option<&TurnRow>,
    ) -> Result<Vec<EvalFact>> {
        let pending = std::mem::take(&mut self.pending);
        let session = &self.session.session_id;
        let created = self.session.session_created_at_ms;
        let reason = crate::store::turn_cache_facts::normalize_stop_reason(
            end["stop_reason"].as_str().unwrap_or("other"),
        );
        let mut facts = Vec::new();
        let mut turn = EvalFact::new(
            Family::Turn,
            EvalLane::Projector,
            row.at_ms,
            &(session, created, row.seq),
        )?;
        turn.envelope = self.envelope(row.seq, row.seq);
        set_dim(&mut turn, "stop_reason", reason);
        turn.measures
            .insert("tool_calls".into(), count(pending.tools.len()));
        if let Some(start) = pending.start_ms {
            measure(&mut turn, "duration_ms", Some(elapsed(row.at_ms, start)));
        }
        project_turn_cache(&mut turn, end, cache);
        let cost = sources::prices::cost(&turn)?;
        facts.extend([turn, cost]);

        for user in pending.user_runs {
            let mut fact = EvalFact::new(
                Family::UserTurn,
                EvalLane::Projector,
                user.at_ms,
                &(session, created, user.seq),
            )?;
            fact.envelope = self.envelope(user.seq, row.seq);
            let normalized = user.text.split_whitespace().collect::<Vec<_>>().join(" ");
            let text_key = hmac_key(self.hmac, normalized.as_bytes());
            let repeated = !self.keys.insert(text_key.clone());
            fact.dims.extend([
                (
                    "after_cancel".into(),
                    json!(self.previous.is_some_and(|(_, cancelled)| cancelled)),
                ),
                (
                    "length_bucket".into(),
                    json!(length_bucket(user.text.chars().count())),
                ),
                ("repeat_of_prior".into(), json!(repeated)),
                ("text_key".into(), json!(text_key)),
            ]);
            measure(
                &mut fact,
                "latency_since_turn_end_ms",
                self.previous.map(|(at, _)| elapsed(user.at_ms, at)),
            );
            facts.push(fact);
        }
        let mut failed_tools = HashSet::new();
        for tool in pending.tools {
            let identity = if tool.name.is_empty() {
                &tool.kind
            } else {
                &tool.name
            };
            let retry = failed_tools.remove(identity);
            if matches!(tool.status.as_str(), "failed" | "cancelled") {
                failed_tools.insert(identity.clone());
            }
            facts.push(tool.fact(self, row.seq, retry)?);
        }
        self.previous = Some((row.at_ms, reason == "cancelled"));
        Ok(facts)
    }
}

impl PendingTurn {
    fn finish_user(&mut self) {
        if let Some(run) = self.user.take() {
            self.user_runs.push(run);
        }
    }

    fn user_chunk(&mut self, event: &EventRow, update: &Value, cmid: Option<&str>) {
        if let Some(cmid) = cmid
            && let Some(prior) = self.user.as_ref().and_then(|run| run.id.as_deref())
            && cmid != prior
        {
            self.finish_user();
        }
        let run = self.user.get_or_insert_with(|| UserRun {
            seq: event.seq,
            at_ms: event.at_ms,
            id: cmid.map(str::to_owned),
            text: String::new(),
        });
        if let Some(text) = update.pointer("/content/text").and_then(Value::as_str) {
            run.text.push_str(text);
        }
    }

    fn tool_update(&mut self, row: &EventRow, update: &Value) {
        let Some(id) = update["toolCallId"].as_str().filter(|id| !id.is_empty()) else {
            return;
        };
        if let Some(&index) = self.tool_index.get(id) {
            self.tools[index].update(row.at_ms, update);
        } else if update["sessionUpdate"] == "tool_call" {
            let mut tool = Tool {
                id: id.to_owned(),
                seq: row.seq,
                at_ms: row.at_ms,
                end_ms: None,
                name: String::new(),
                kind: String::new(),
                status: String::new(),
                response_bytes: None,
            };
            tool.update(row.at_ms, update);
            // The canonical start row may already contain a coalesced completion.
            // Its timestamp still belongs to the start.
            tool.end_ms = None;
            self.tool_index.insert(id.to_owned(), self.tools.len());
            self.tools.push(tool);
        }
    }
}

impl Tool {
    fn update(&mut self, at_ms: i64, update: &Value) {
        if let Some(name) = update["name"]
            .as_str()
            .or(update["title"].as_str().filter(|s| s.starts_with("mcp__")))
        {
            name.clone_into(&mut self.name);
        }
        if let Some(kind) = update["kind"].as_str() {
            kind.clone_into(&mut self.kind);
        }
        if let Some(status) = update["status"].as_str() {
            status.clone_into(&mut self.status);
            self.end_ms = matches!(status, "completed" | "failed" | "cancelled").then_some(at_ms);
        }
        if let Some(response) = update.get("content").or_else(|| update.get("rawOutput")) {
            self.response_bytes = Some(count(response.to_string().len()));
        }
    }

    fn fact(&self, mapper: &EventMapper<'_>, turn_seq: i64, retry: bool) -> Result<EvalFact> {
        let session = mapper.session;
        let mut fact = EvalFact::new(
            Family::ToolCall,
            EvalLane::Projector,
            self.at_ms,
            &(&session.session_id, session.session_created_at_ms, &self.id),
        )?;
        fact.envelope = mapper.envelope(self.seq, turn_seq);
        let (origin, name) = match self
            .name
            .strip_prefix("mcp__")
            .and_then(|name| name.split_once("__"))
        {
            Some(("cowboy" | "matrix", name)) => ("matrix_mcp", name),
            Some(("zion", name)) => ("zion_mcp", name),
            Some(_) => ("other_mcp", "other"),
            None => ("native", "other"),
        };
        set_dim(&mut fact, "tool_origin", origin);
        set_dim(&mut fact, "tool_kind", &self.kind);
        set_dim(&mut fact, "tool_name", name);
        set_dim(
            &mut fact,
            "status",
            match self.status.as_str() {
                status @ ("completed" | "failed" | "cancelled") => status,
                _ => "unknown",
            },
        );
        fact.dims.insert("retry_of_same_tool".into(), json!(retry));
        measure(
            &mut fact,
            "duration_ms",
            self.end_ms.map(|end| elapsed(end, self.at_ms)),
        );
        measure(&mut fact, "response_bytes", self.response_bytes);
        Ok(fact)
    }
}

fn project_turn_cache(fact: &mut EvalFact, end: &Value, cache: Option<&TurnRow>) {
    if let Some(cache) = cache.filter(|cache| cache.provider.is_some()) {
        fact.envelope.provider.clone_from(&cache.provider);
        fact.envelope.provider_version = cache.provider_version.clone().filter(|v| !v.is_empty());
        fact.envelope.account_id = cache.provider_account_id.clone().filter(|v| !v.is_empty());
        if cache.model.is_some() {
            fact.envelope.model.clone_from(&cache.model);
        }
        set_dim(
            fact,
            "prompt_origin",
            cache.prompt_origin.as_deref().unwrap_or("unknown"),
        );
        if let Some(cause) = &cache.resume_cause {
            set_dim(fact, "resume_cause", cause);
        }
        fact.dims
            .insert("renewed".into(), json!(cache.renewed.unwrap_or_default()));
        fact.dims.insert(
            "compacted".into(),
            json!(cache.compacted.unwrap_or_default()),
        );
        for (name, value) in [
            ("input", cache.input),
            (
                "uncached_input",
                cache
                    .uncached_input
                    .or_else(|| fresh_input(cache.input, cache.cache_read, cache.cache_write)),
            ),
            ("cache_read", cache.cache_read),
            ("cache_write", cache.cache_write),
            ("output", cache.output),
            ("reasoning", cache.reasoning),
            ("idle_gap_ms", cache.idle_gap_ms),
        ] {
            measure(fact, name, value);
        }
    } else {
        let usage = TurnUsage::deserialize(&end["usage"]).ok();
        let provider = fact.envelope.provider.as_deref().unwrap_or_default();
        if let Some(usage) = normalize_turn_usage_for_provider(provider, usage.as_ref()) {
            for (name, value) in [
                ("input", Some(usage.inclusive_input_tokens)),
                (
                    "uncached_input",
                    fresh_input(
                        Some(usage.inclusive_input_tokens),
                        usage.cached_read_tokens,
                        usage.cache_write_tokens,
                    ),
                ),
                ("cache_read", usage.cached_read_tokens),
                ("cache_write", usage.cache_write_tokens),
                ("output", Some(usage.output_tokens)),
                ("reasoning", usage.reasoning_tokens),
            ] {
                measure(fact, name, value);
            }
        }
    }
}

fn fresh_input(input: Option<i64>, read: Option<i64>, write: Option<i64>) -> Option<i64> {
    Some(
        input?
            .saturating_sub(read?)
            .saturating_sub(write.unwrap_or(0)),
    )
}

use serde::Deserialize as _;

pub fn set_dim(fact: &mut EvalFact, name: &str, value: &str) {
    let recognized = fact.family.spec().dims.iter().any(|(key, spec)| {
        *key == name
            && match spec {
                DimSpec::Closed(values) => values.contains(&value),
                DimSpec::Token48 => super::is_token48(value),
                _ => false,
            }
    });
    fact.dims.insert(
        name.to_owned(),
        json!(if recognized { value } else { "other" }),
    );
}

pub fn measure(fact: &mut EvalFact, name: &str, value: Option<i64>) {
    if let Some(value) = value.filter(|value| *value >= 0) {
        fact.measures.insert(name.to_owned(), value);
    }
}

pub fn count(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn elapsed(end_ms: i64, start_ms: i64) -> i64 {
    end_ms.saturating_sub(start_ms).max(0)
}

fn length_bucket(length: usize) -> &'static str {
    match length {
        0..=31 => "0-31",
        32..=255 => "32-255",
        256..=2047 => "256-2047",
        _ => "2048+",
    }
}

/// HMAC-SHA256 with the ledger's fixed 32-byte key, truncated to 64 bits.
#[must_use]
pub fn hmac_key(key: &[u8; 32], bytes: &[u8]) -> String {
    let mut inner = [0x36; 64];
    let mut outer = [0x5c; 64];
    for (index, byte) in key.iter().enumerate() {
        inner[index] ^= byte;
        outer[index] ^= byte;
    }
    let inner_hash = Sha256::new()
        .chain_update(inner)
        .chain_update(bytes)
        .finalize();
    let digest = Sha256::new()
        .chain_update(outer)
        .chain_update(inner_hash)
        .finalize();
    format!("{digest:x}")[..16].to_owned()
}
