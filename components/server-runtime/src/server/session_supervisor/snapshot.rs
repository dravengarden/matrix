//! Read-only observation snapshot builder for `session-supervisor`.
//!
//! Reads ONLY existing Controller state (`Hub`, `account_controls`, cached
//! usage, `peer_watches`, `Store::agents`, `Store::session_widget_generation`).
//! Never mutates the Hub, never parses displayed text, and never sends
//! requests to any provider. Unknown facts remain `unknown`.

use super::DELEGATED_QUOTA_WAIT_MS;
use crate::account_controls;
use crate::agent_model::Status;
use crate::core::SessionMeta;
use crate::digest::hex_sha256;
use crate::server::AppState;
use crate::server::provider_accounts::controls::{self, ConfirmedQuotaHold, QuotaHoldCheck};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

/// Cached provider usage older than this is treated as stale (`unknown`).
pub(crate) const MAX_CACHED_USAGE_AGE_MS: i64 = 15 * 60 * 1_000;
const MAX_USABLE_AGENTS: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaHoldFact {
    pub status: String,
    pub account_id: Option<String>,
    pub provider_id: Option<String>,
    pub quota_group: Option<String>,
    pub cause_id: Option<String>,
    pub cause_epoch: Option<String>,
    pub reason: Option<String>,
    pub reset_at_ms: Option<i64>,
    pub observed_at_ms: Option<i64>,
}

impl QuotaHoldFact {
    pub fn none(observed_at_ms: i64) -> Self {
        Self {
            status: "none".into(),
            account_id: None,
            provider_id: None,
            quota_group: None,
            cause_id: None,
            cause_epoch: None,
            reason: None,
            reset_at_ms: None,
            observed_at_ms: Some(observed_at_ms),
        }
    }

    pub fn unknown(account_id: Option<String>, provider_id: Option<String>) -> Self {
        Self {
            status: "unknown".into(),
            account_id,
            provider_id,
            quota_group: None,
            cause_id: None,
            cause_epoch: None,
            reason: None,
            reset_at_ms: None,
            observed_at_ms: None,
        }
    }

    pub fn confirmed(hold: ConfirmedQuotaHold, observed_at_ms: i64) -> Self {
        Self {
            status: "confirmed".into(),
            account_id: Some(hold.account_id),
            provider_id: Some(hold.provider_id),
            quota_group: hold.quota_group,
            cause_id: Some(hold.cause_id),
            cause_epoch: Some(hold.cause_epoch),
            reason: Some(hold.reason),
            reset_at_ms: hold.reset_at_ms,
            observed_at_ms: Some(observed_at_ms),
        }
    }

    pub fn matches_cause(&self, cause_id: &str, cause_epoch: &str, now_ms: i64) -> bool {
        self.status == "confirmed"
            && self.reset_at_ms.is_none_or(|reset| reset > now_ms)
            && self
                .cause_id
                .as_deref()
                .zip(self.cause_epoch.as_deref())
                .is_some_and(|(self_id, self_epoch)| {
                    account_controls::outage_keys_reconcile(
                        self_id,
                        self_epoch,
                        self.reset_at_ms,
                        cause_id,
                        cause_epoch,
                        None,
                    )
                })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegatedChildWatchFact {
    pub child_session_id: String,
    pub child_title: String,
    pub prompt_id: String,
    pub task_id: Option<String>,
    pub started_at_ms: i64,
    pub prompt_still_queued: bool,
    pub quota_hold: QuotaHoldFact,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsableAgentFact {
    pub agent_id: String,
    pub name: String,
    pub provider_id: String,
    pub account_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisionSnapshot {
    #[serde(rename = "type")]
    pub kind: String,
    pub session_id: String,
    pub account_id: Option<String>,
    pub incarnation: i64,
    pub clear_gen: i64,
    pub session_rev: u64,
    pub account_control_rev: i64,
    pub now_ms: i64,
    pub is_replay: bool,
    pub has_waiting_work: bool,
    pub quota_hold: QuotaHoldFact,
    pub watched_children: Vec<DelegatedChildWatchFact>,
    pub usable_agents: Vec<UsableAgentFact>,
}

/// Snapshot bundled with its volatile-free fact digest and earliest future
/// time threshold (`> now_ms`) that would require a new Pack turn.
pub(crate) struct BuiltSnapshot {
    pub snapshot: SupervisionSnapshot,
    pub fact_digest: String,
    pub next_due_at_ms: Option<i64>,
}

#[derive(Serialize)]
struct StableQuotaHold<'a> {
    status: &'a str,
    account_id: Option<&'a str>,
    provider_id: Option<&'a str>,
    quota_group: Option<&'a str>,
    cause_id: Option<&'a str>,
    cause_epoch: Option<&'a str>,
    reason: Option<&'a str>,
    reset_at_ms: Option<i64>,
}

impl<'a> From<&'a QuotaHoldFact> for StableQuotaHold<'a> {
    fn from(fact: &'a QuotaHoldFact) -> Self {
        Self {
            status: &fact.status,
            account_id: fact.account_id.as_deref(),
            provider_id: fact.provider_id.as_deref(),
            quota_group: fact.quota_group.as_deref(),
            cause_id: fact.cause_id.as_deref(),
            cause_epoch: fact.cause_epoch.as_deref(),
            reason: fact.reason.as_deref(),
            reset_at_ms: fact.reset_at_ms,
        }
    }
}

#[derive(Serialize)]
struct StableDelegatedChild<'a> {
    child_session_id: &'a str,
    child_title: &'a str,
    prompt_id: &'a str,
    task_id: Option<&'a str>,
    started_at_ms: i64,
    prompt_still_queued: bool,
    quota_hold: StableQuotaHold<'a>,
}

#[derive(Serialize)]
struct StableSnapshotFacts<'a> {
    session_id: &'a str,
    account_id: Option<&'a str>,
    incarnation: i64,
    clear_gen: i64,
    has_waiting_work: bool,
    quota_hold: StableQuotaHold<'a>,
    watched_children: Vec<StableDelegatedChild<'a>>,
    usable_agents: &'a [UsableAgentFact],
}

/// Canonical digest of the non-volatile facts in `snapshot`. Excludes
/// `session_rev`, `account_control_rev`, `now_ms`, `is_replay`, every
/// `observed_at_ms`, and any derived `waiting_ms`.
pub(crate) fn stable_fact_digest(snapshot: &SupervisionSnapshot) -> String {
    let stable = StableSnapshotFacts {
        session_id: &snapshot.session_id,
        account_id: snapshot.account_id.as_deref(),
        incarnation: snapshot.incarnation,
        clear_gen: snapshot.clear_gen,
        has_waiting_work: snapshot.has_waiting_work,
        quota_hold: StableQuotaHold::from(&snapshot.quota_hold),
        watched_children: snapshot
            .watched_children
            .iter()
            .map(|child| StableDelegatedChild {
                child_session_id: &child.child_session_id,
                child_title: &child.child_title,
                prompt_id: &child.prompt_id,
                task_id: child.task_id.as_deref(),
                started_at_ms: child.started_at_ms,
                prompt_still_queued: child.prompt_still_queued,
                quota_hold: StableQuotaHold::from(&child.quota_hold),
            })
            .collect(),
        usable_agents: &snapshot.usable_agents,
    };
    let bytes = serde_json::to_vec(&stable).expect("stable supervisor snapshot serializes");
    hex_sha256(&bytes)
}

fn push_future_due(earliest: &mut Option<i64>, candidate_ms: i64, now_ms: i64) {
    if candidate_ms > now_ms {
        *earliest = Some(earliest.map_or(candidate_ms, |cur| cur.min(candidate_ms)));
    }
}

fn cached_usage_stale_at(fact: &QuotaHoldFact) -> Option<i64> {
    if fact.status == "unknown" {
        return None;
    }
    fact.observed_at_ms
        .filter(|&ts| ts > 0)
        .map(|ts| ts.saturating_add(MAX_CACHED_USAGE_AGE_MS).saturating_add(1))
}

fn inspect_session_quota_hold_with_stale(
    state: &AppState,
    meta: &SessionMeta,
    now_ms: i64,
) -> (QuotaHoldFact, i64, Option<i64>) {
    match controls::inspect_quota_hold(&state.accounts, meta, now_ms) {
        QuotaHoldCheck::Confirmed(hold) => {
            let rev = hold.control_revision;
            (QuotaHoldFact::confirmed(hold, now_ms), rev, None)
        }
        QuotaHoldCheck::None { control_revision } => {
            // Governed accounts without an applicable account_controls hold
            // (such as named Claude accounts today or a sibling Antigravity
            // quota group) may still have a confirmed cached-usage hold, unless
            // the account is stopped by a higher-severity control state.
            if !controls::account_is_stopped(&state.accounts, meta.provider_account_id.as_str()) {
                let cached = inspect_cached_usage_hold(state, meta, now_ms);
                if cached.status == "confirmed" {
                    let stale_at = cached_usage_stale_at(&cached);
                    return (cached, control_revision, stale_at);
                }
            }
            (QuotaHoldFact::none(now_ms), control_revision, None)
        }
        QuotaHoldCheck::Unknown => {
            let fact = inspect_cached_usage_hold(state, meta, now_ms);
            let stale_at = cached_usage_stale_at(&fact);
            (fact, 0, stale_at)
        }
    }
}

/// Inspect confirmed quota holds for `meta` from existing Controller state
/// (account controls first, then fresh cached usage for non-governed providers).
pub(crate) fn inspect_session_quota_hold(
    state: &AppState,
    meta: &SessionMeta,
    now_ms: i64,
) -> (QuotaHoldFact, i64) {
    let (fact, rev, _) = inspect_session_quota_hold_with_stale(state, meta, now_ms);
    (fact, rev)
}

fn service_usage_provider(provider_id: &str) -> Option<&'static str> {
    match provider_id {
        "claude-code" | "matrix-pi-anthropic" => Some("anthropic"),
        "codex" => Some("codex"),
        "antigravity" => Some("antigravity"),
        _ => None,
    }
}

fn provider_display_name(provider_id: &str) -> &str {
    match provider_id {
        "claude-code" => "Claude",
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        other => other,
    }
}

fn window_display_label(window_minutes: Option<i64>, fallback: &str) -> String {
    match window_minutes {
        Some(m) if m >= 10_080 => "weekly".into(),
        Some(m) if m >= 1_440 => format!("{}d", m / 1_440),
        Some(m) if m >= 60 => format!("{}h", m / 60),
        Some(m) if m > 0 => format!("{m}m"),
        _ => fallback.to_owned(),
    }
}

fn parse_reset_ms(value: &Value) -> Option<i64> {
    if let Some(secs) = value.as_i64().or_else(|| {
        value
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 1.0 && *v <= 9_007_199_254_740_991.0)
            .and_then(|v| format!("{:.0}", v.trunc()).parse::<i64>().ok())
    }) {
        if secs <= 0 {
            return None;
        }
        // Epoch seconds (< 1e12) vs epoch milliseconds.
        return Some(if secs < 1_000_000_000_000 {
            secs.saturating_mul(1_000)
        } else {
            secs
        });
    }
    value
        .as_str()
        .and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw).ok())
        .map(|dt| dt.timestamp_millis())
}

struct ExhaustedWindow {
    window_id: String,
    quota_group: Option<String>,
    label: String,
    reset_at_ms: i64,
}

fn check_bucket_window(
    window_id: String,
    fallback_label: &str,
    obj: &serde_json::Map<String, Value>,
    now_ms: i64,
) -> Option<ExhaustedWindow> {
    let pct = obj
        .get("usedPercent")
        .or_else(|| obj.get("utilization"))
        .and_then(Value::as_f64)?;
    if !pct.is_finite() || pct < 100.0 {
        return None;
    }
    let reset_at_ms = obj
        .get("resetsAt")
        .or_else(|| obj.get("resets_at"))
        .and_then(parse_reset_ms)?;
    if reset_at_ms <= now_ms {
        return None;
    }
    let mins = obj.get("windowDurationMins").and_then(Value::as_i64);
    Some(ExhaustedWindow {
        quota_group: Some(window_id.clone()),
        window_id,
        label: window_display_label(mins, fallback_label),
        reset_at_ms,
    })
}

fn extract_exhausted_window(
    provider_id: &str,
    session_group: Option<&str>,
    rate_limits: &Value,
    now_ms: i64,
) -> Option<ExhaustedWindow> {
    let root = rate_limits.as_object()?;
    let mut found: Vec<ExhaustedWindow> = Vec::new();
    // Direct Claude OAuth collector shape (`five_hour` / `seven_day`).
    for (key, label) in [("five_hour", "5h"), ("seven_day", "weekly")] {
        if let Some(obj) = root.get(key).and_then(Value::as_object)
            && let Some(hit) = check_bucket_window(key.into(), label, obj, now_ms)
        {
            found.push(hit);
        }
    }
    // Generic normalized `rateLimits` (`primary` / `secondary` or single `utilization`).
    if let Some(rl) = root.get("rateLimits").and_then(Value::as_object) {
        for (slot, fallback) in [("primary", "primary"), ("secondary", "secondary")] {
            if let Some(obj) = rl.get(slot).and_then(Value::as_object)
                && let Some(hit) = check_bucket_window(slot.into(), fallback, obj, now_ms)
            {
                found.push(hit);
            }
        }
        if let Some(kind) = rl.get("rateLimitType").and_then(Value::as_str)
            && let Some(hit) = check_bucket_window(kind.into(), kind, rl, now_ms)
        {
            found.push(hit);
        }
    }
    // Bucketed `rateLimitsByLimitId`, filtered by the same quota-group scope
    // check as the dispatch gate so a Gemini-only bucket never holds a
    // Claude/GPT session (and vice versa).
    if let Some(buckets) = root.get("rateLimitsByLimitId").and_then(Value::as_object) {
        for (bucket_id, bucket_val) in buckets {
            if let Some(bucket) = bucket_val.as_object() {
                let limit_name = bucket.get("limitName").and_then(Value::as_str);
                let bucket_scope =
                    account_controls::usage_bucket_scope(provider_id, bucket_id, limit_name);
                if !account_controls::rate_limit_applies(bucket_scope, session_group) {
                    continue;
                }
                let group_name = bucket_scope.map_or_else(|| bucket_id.clone(), str::to_owned);
                for (slot, fallback) in [("primary", "primary"), ("secondary", "secondary")] {
                    if let Some(obj) = bucket.get(slot).and_then(Value::as_object)
                        && let Some(mut hit) = check_bucket_window(
                            format!("{bucket_id}-{slot}"),
                            fallback,
                            obj,
                            now_ms,
                        )
                    {
                        hit.quota_group = Some(group_name.clone());
                        found.push(hit);
                    }
                }
            }
        }
    }
    found.into_iter().max_by_key(|item| item.reset_at_ms)
}

fn evaluate_cached_usage(
    provider_id: &str,
    account_id: &str,
    session_group: Option<&str>,
    usage: &Value,
    has_error: bool,
    now_ms: i64,
) -> QuotaHoldFact {
    let unknown =
        || QuotaHoldFact::unknown(Some(account_id.to_owned()), Some(provider_id.to_owned()));
    if has_error {
        return unknown();
    }
    let stale = usage
        .get("refresh")
        .and_then(|r| r.get("stale"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if stale {
        return unknown();
    }
    let Some(observed_at_ms) = usage.get("observed_at_ms").and_then(Value::as_i64) else {
        return unknown();
    };
    if observed_at_ms <= 0
        || now_ms < observed_at_ms
        || now_ms.saturating_sub(observed_at_ms) > MAX_CACHED_USAGE_AGE_MS
    {
        return unknown();
    }
    let Some(rate_limits) = usage.get("rate_limits") else {
        return unknown();
    };
    if let Some(hit) = extract_exhausted_window(provider_id, session_group, rate_limits, now_ms) {
        let normalized_group = account_controls::normalize_quota_group(
            hit.quota_group.as_deref().or(Some(&hit.window_id)),
        );
        let cause_id = account_controls::canonical_outage_cause_id(
            provider_id,
            account_id,
            Some(&normalized_group),
        );
        let cause_epoch = account_controls::canonical_outage_epoch(Some(hit.reset_at_ms));
        return QuotaHoldFact {
            status: "confirmed".into(),
            account_id: Some(account_id.to_owned()),
            provider_id: Some(provider_id.to_owned()),
            quota_group: Some(normalized_group),
            cause_id: Some(cause_id),
            cause_epoch: Some(cause_epoch),
            reason: Some(format!(
                "{} {} limit reached",
                provider_display_name(provider_id),
                hit.label
            )),
            reset_at_ms: Some(hit.reset_at_ms),
            observed_at_ms: Some(observed_at_ms),
        };
    }
    QuotaHoldFact::none(observed_at_ms)
}

fn inspect_cached_usage_hold(state: &AppState, meta: &SessionMeta, now_ms: i64) -> QuotaHoldFact {
    let account_id = meta.provider_account_id.as_str();
    let session_group = controls::session_dispatch_group(&state.accounts, meta);
    let unknown =
        || QuotaHoldFact::unknown(Some(account_id.to_owned()), Some(meta.provider.clone()));
    if !meta.provider_account_id.is_default() {
        let Some(owner) = meta.owner_user_id.as_deref() else {
            return unknown();
        };
        let Some(entry) = state.usage.native.peek(owner, account_id) else {
            return unknown();
        };
        let Some(usage) = entry.usage.as_ref() else {
            return unknown();
        };
        return evaluate_cached_usage(
            &meta.provider,
            account_id,
            session_group,
            usage,
            entry.error.is_some(),
            now_ms,
        );
    }
    let Some(usage_key) = service_usage_provider(&meta.provider) else {
        return unknown();
    };
    let Some(rows) = state.usage.try_cached_providers() else {
        return unknown();
    };
    let Some(row) = rows.into_iter().find(|item| item.provider == usage_key) else {
        return unknown();
    };
    let stale = row.refresh.as_ref().is_some_and(|r| r.stale);
    let usage_json = serde_json::json!({
        "observed_at_ms": row.observed_at_ms,
        "rate_limits": row.rate_limits,
        "refresh": { "stale": stale },
    });
    evaluate_cached_usage(
        &meta.provider,
        account_id,
        session_group,
        &usage_json,
        row.error.is_some(),
        now_ms,
    )
}

pub(crate) fn session_has_waiting_work(
    state: &AppState,
    meta: &SessionMeta,
    hold_confirmed: bool,
) -> bool {
    let queued = state
        .hub
        .queue_and_drafts(&meta.id, |_| true)
        .is_some_and(|(queue, _)| !queue.is_empty());
    queued || meta.resource_wait.is_some() || (meta.status == Status::Busy && hold_confirmed)
}

fn collect_watched_children_with_stale(
    state: &AppState,
    parent: &SessionMeta,
    now_ms: i64,
) -> Vec<(DelegatedChildWatchFact, Option<i64>)> {
    let Some(owner) = parent.owner_user_id.as_deref() else {
        return Vec::new();
    };
    let watches = state
        .peer_watches
        .watched_targets_for_sender(&parent.id, owner);
    let mut out = Vec::with_capacity(watches.len());
    for watch in watches {
        let Some(child_info) = state.hub.session_info(&watch.target) else {
            continue;
        };
        let child = &child_info.meta;
        if child.owner_user_id.as_deref() != Some(owner)
            || child.closing
            || child.trashed_at_ms.is_some()
        {
            continue;
        }
        let prompt_still_queued = state
            .hub
            .queued_message(&watch.target, &watch.prompt)
            .is_some();
        let (quota_hold, _, stale_at) = inspect_session_quota_hold_with_stale(state, child, now_ms);
        let child_title = if child.title.trim().is_empty() {
            child.id.clone()
        } else {
            child.title.clone()
        };
        out.push((
            DelegatedChildWatchFact {
                child_session_id: watch.target,
                child_title,
                prompt_id: watch.prompt,
                task_id: watch.task_id,
                started_at_ms: watch.started_at_ms,
                prompt_still_queued,
                quota_hold,
            },
            stale_at,
        ));
    }
    out.sort_unstable_by(|(left, _), (right, _)| {
        left.started_at_ms
            .cmp(&right.started_at_ms)
            .then_with(|| left.child_session_id.cmp(&right.child_session_id))
            .then_with(|| left.prompt_id.cmp(&right.prompt_id))
    });
    out
}

pub(crate) fn collect_watched_children(
    state: &AppState,
    parent: &SessionMeta,
    now_ms: i64,
) -> Vec<DelegatedChildWatchFact> {
    collect_watched_children_with_stale(state, parent, now_ms)
        .into_iter()
        .map(|(fact, _)| fact)
        .collect()
}

async fn collect_usable_agents(
    state: &AppState,
    owner: &str,
    blocked_accounts: &HashSet<String>,
    now_ms: i64,
) -> Vec<UsableAgentFact> {
    let Some(store) = state.store.as_ref() else {
        return Vec::new();
    };
    let Ok(agents) = store.agents(owner).await else {
        return Vec::new();
    };
    let registry = store.provider_accounts(owner).await.ok();
    let mut usable = Vec::new();
    for (agent_id, agent) in agents {
        if agent.archived {
            continue;
        }
        let account_id = &agent.definition.account_id;
        if blocked_accounts.contains(account_id) {
            continue;
        }
        if let Some(reg) = registry.as_ref() {
            let available = reg
                .accounts
                .iter()
                .find(|acct| acct.id.as_str() == account_id)
                .is_some_and(|acct| acct.available() && !acct.revoking);
            if !available {
                continue;
            }
        }
        if controls::account_has_active_issue(&state.accounts, account_id, now_ms) {
            continue;
        }
        let provider_id = agent
            .definition
            .backend_id
            .split('.')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(&agent.definition.runtime)
            .to_owned();
        let agent_group = (provider_id == "antigravity")
            .then(|| {
                agent
                    .definition
                    .model
                    .as_str()
                    .and_then(account_controls::quota_group)
            })
            .flatten();
        if let Some(entry) = state.usage.native.peek(owner, account_id)
            && let Some(usage) = entry.usage.as_ref()
            && evaluate_cached_usage(
                &provider_id,
                account_id,
                agent_group,
                usage,
                entry.error.is_some(),
                now_ms,
            )
            .status
                == "confirmed"
        {
            continue;
        }
        usable.push(UsableAgentFact {
            agent_id,
            name: agent.name,
            provider_id,
            account_id: account_id.clone(),
        });
    }
    usable.sort_unstable_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.agent_id.cmp(&right.agent_id))
    });
    usable.truncate(MAX_USABLE_AGENTS);
    usable
}

pub(crate) async fn build_snapshot(
    state: &AppState,
    meta: &SessionMeta,
    session_rev: u64,
    now_ms: i64,
    is_replay: bool,
) -> BuiltSnapshot {
    let clear_gen = match state.store.as_ref() {
        Some(store) => store
            .session_widget_generation(&meta.id)
            .await
            .unwrap_or(0)
            .max(0),
        None => 0,
    };
    let (mut quota_hold, account_control_rev, direct_stale_at) =
        inspect_session_quota_hold_with_stale(state, meta, now_ms);
    state
        .session_supervisor
        .reconcile_hold_outage(&mut quota_hold, now_ms);
    let hold_confirmed = quota_hold.status == "confirmed";
    let has_waiting_work = session_has_waiting_work(state, meta, hold_confirmed);
    let watched_with_stale = collect_watched_children_with_stale(state, meta, now_ms);

    let mut next_due_at_ms = None;
    if hold_confirmed && let Some(reset_at) = quota_hold.reset_at_ms {
        push_future_due(&mut next_due_at_ms, reset_at, now_ms);
    }
    if let Some(stale_at) = direct_stale_at {
        push_future_due(&mut next_due_at_ms, stale_at, now_ms);
    }

    let mut blocked_accounts = HashSet::new();
    if hold_confirmed && let Some(acct) = quota_hold.account_id.as_ref() {
        blocked_accounts.insert(acct.clone());
    }
    let mut watched_children = Vec::with_capacity(watched_with_stale.len());
    for (mut child, child_stale_at) in watched_with_stale {
        state
            .session_supervisor
            .reconcile_hold_outage(&mut child.quota_hold, now_ms);
        if child.quota_hold.status == "confirmed" {
            if let Some(acct) = child.quota_hold.account_id.as_ref() {
                blocked_accounts.insert(acct.clone());
            }
            if child.prompt_still_queued && child.started_at_ms > 0 {
                push_future_due(
                    &mut next_due_at_ms,
                    child.started_at_ms.saturating_add(DELEGATED_QUOTA_WAIT_MS),
                    now_ms,
                );
            }
            if let Some(reset_at) = child.quota_hold.reset_at_ms {
                push_future_due(&mut next_due_at_ms, reset_at, now_ms);
            }
        }
        if let Some(stale_at) = child_stale_at {
            push_future_due(&mut next_due_at_ms, stale_at, now_ms);
        }
        watched_children.push(child);
    }
    let usable_agents = match meta.owner_user_id.as_deref() {
        Some(owner) => collect_usable_agents(state, owner, &blocked_accounts, now_ms).await,
        None => Vec::new(),
    };
    let incarnation = meta.created_at_ms.unwrap_or(1).max(0);
    let snapshot = SupervisionSnapshot {
        kind: "observe".into(),
        session_id: meta.id.clone(),
        account_id: Some(meta.provider_account_id.as_str().to_owned()),
        incarnation,
        clear_gen,
        session_rev,
        account_control_rev: account_control_rev.max(0),
        now_ms,
        is_replay,
        has_waiting_work,
        quota_hold,
        watched_children,
        usable_agents,
    };
    let fact_digest = stable_fact_digest(&snapshot);
    BuiltSnapshot {
        snapshot,
        fact_digest,
        next_due_at_ms,
    }
}

/// Direct synchronous live verification for `notifications::input_still_waits`
/// and pre-insert notification checks. Never trusts cached Pack state.
pub(crate) fn session_waits_for_cause_sync(
    state: &AppState,
    session_id: &str,
    owner: &str,
    cause_id: &str,
    cause_epoch: &str,
    now_ms: i64,
) -> bool {
    let Some(info) = state.hub.session_info(session_id) else {
        return false;
    };
    let meta = &info.meta;
    if meta.owner_user_id.as_deref() != Some(owner)
        || meta.system
        || meta.closing
        || meta.trashed_at_ms.is_some()
        || state.hub.is_managed_child(&meta.id)
    {
        return false;
    }
    let (direct_hold, _) = inspect_session_quota_hold(state, meta, now_ms);
    if direct_hold.matches_cause(cause_id, cause_epoch, now_ms)
        && session_has_waiting_work(state, meta, true)
    {
        return true;
    }
    let watched = collect_watched_children(state, meta, now_ms);
    watched.into_iter().any(|child| {
        child.prompt_still_queued
            && child.started_at_ms > 0
            && now_ms >= child.started_at_ms
            && now_ms.saturating_sub(child.started_at_ms) >= DELEGATED_QUOTA_WAIT_MS
            && child
                .quota_hold
                .matches_cause(cause_id, cause_epoch, now_ms)
    })
}
