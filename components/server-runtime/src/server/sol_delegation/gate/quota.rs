//! Named-account quota evidence. Never use the aggregate usage card or a
//! model-specific bucket as a substitute for the resolved account's windows.
use super::*;
use crate::server::provider_accounts::usage::{read_one, refresh_one};
use std::collections::HashMap;
use std::future::Future;
use std::sync::OnceLock;
use std::time::Duration;

const REFRESH_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(super) struct Decision {
    pub snapshot: GateSnapshot,
    pub reason: &'static str,
}

impl Decision {
    fn unavailable(reason: &'static str) -> Self {
        Self {
            snapshot: GateSnapshot::new(false, QUOTA, None),
            reason,
        }
    }

    fn quota(remaining: f64, minimum: i64, blocked: bool) -> Self {
        let available = !blocked
            && (crate::server::managed_calls::relaxed_first_party_provider("codex")
                || remaining > minimum as f64);
        Self {
            snapshot: GateSnapshot::new(
                available,
                if available { "available" } else { QUOTA },
                Some(remaining),
            ),
            reason: if blocked {
                "Codex reports an account-level usage restriction."
            } else if available {
                "Codex account quota is available."
            } else {
                "A Codex account window is at or below the Service quota minimum."
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Freshness {
    Fresh,
    Old,
    Missing,
    Error,
}

fn freshness(read: &Value, now: i64, interval: i64) -> Freshness {
    let usage = &read["usage"];
    let Some(observed) = usage["observed_at_ms"].as_i64() else {
        return Freshness::Missing;
    };
    if usage["refresh"]["stale"] == true {
        Freshness::Error
    } else if now.saturating_sub(observed) > interval {
        Freshness::Old
    } else {
        Freshness::Fresh
    }
}

fn raw_blocked(value: &Value) -> bool {
    value["ordinaryUsageAllowed"] == false
        || !value["rateLimitReachedType"].is_null()
        || value["spendControlReached"] == true
}

fn account_buckets(limits: &Value) -> Vec<&Value> {
    // An empty (or model-only) by-id map supplies no account evidence. Only
    // an absent map falls back to the legacy rateLimits bucket.
    let buckets = if limits["rateLimitsByLimitId"].is_null() {
        vec![&limits["rateLimits"]]
    } else {
        limits["rateLimitsByLimitId"]
            .as_object()
            .map(|map| map.values().collect())
            .unwrap_or_default()
    };
    buckets
        .into_iter()
        .filter(|bucket| {
            bucket.is_object() && bucket["limitName"].as_str().is_none_or(str::is_empty)
        })
        .collect()
}

fn windows(usage: &Value, minimum: i64) -> Decision {
    let limits = &usage["rate_limits"];
    let mut blocked = raw_blocked(usage) || raw_blocked(limits);
    let mut remaining: Option<f64> = None;
    for bucket in account_buckets(limits) {
        blocked |= raw_blocked(bucket);
        // A window's duration, not primary/secondary position or bucket ID,
        // identifies it. Check *every* account window, including new lengths.
        for window in bucket
            .as_object()
            .into_iter()
            .flat_map(|object| object.values())
        {
            if !window["windowDurationMins"]
                .as_f64()
                .is_some_and(|mins| mins > 0.0)
            {
                continue;
            }
            let Some(used) = window["usedPercent"]
                .as_f64()
                .filter(|used| (0.0..=100.0).contains(used))
            else {
                return Decision::unavailable("Codex account window usage is unavailable.");
            };
            let left = 100.0 - used;
            remaining = Some(remaining.map_or(left, |minimum| minimum.min(left)));
        }
    }
    match remaining {
        Some(remaining) => Decision::quota(remaining, minimum, blocked),
        None => Decision::unavailable("No account-level Codex quota window was reported."),
    }
}

fn evaluate(read: &Value, now: i64, interval: i64, minimum: i64) -> Decision {
    match freshness(read, now, interval) {
        Freshness::Missing => Decision::unavailable("No Codex usage observation is available."),
        Freshness::Error => {
            Decision::unavailable("The Codex usage observation is stale after a collection error.")
        }
        // A successful older observation may still be authoritative when the
        // shared limiter says another collection is not due. Admission tries
        // one bounded refresh before relying on it.
        Freshness::Fresh | Freshness::Old => windows(&read["usage"], minimum),
    }
}

async fn read_with_refresh<R, F>(
    mut read: impl FnMut() -> R,
    refresh: impl FnOnce() -> F,
    now: impl Fn() -> i64,
    interval: i64,
    minimum: i64,
) -> Decision
where
    R: Future<Output = Result<Value, &'static str>>,
    F: Future<Output = Result<(), &'static str>>,
{
    let mut observation = read().await.unwrap_or(Value::Null);
    if freshness(&observation, now(), interval) != Freshness::Fresh {
        // refresh_one owns its in-flight collection, including the existing
        // per-account budget. Timeout detaches that owner, never cancels it or
        // retries a possibly sent Provider request.
        let refreshed = tokio::time::timeout(REFRESH_WAIT, refresh()).await;
        observation = read().await.unwrap_or(Value::Null);
        if !matches!(refreshed, Ok(Ok(())))
            && freshness(&observation, now(), interval) != Freshness::Fresh
        {
            return Decision::unavailable(
                "Codex usage could not be refreshed within the admission window.",
            );
        }
    }
    evaluate(&observation, now(), interval, minimum)
}

#[derive(Default)]
pub(super) struct Cache {
    owners: parking_lot::Mutex<HashMap<String, Owner>>,
    observer: OnceLock<()>,
}

#[derive(Default)]
struct Owner {
    account: Option<ProviderAccountId>,
    snapshot: Option<GateSnapshot>,
    epoch: u64,
    reads: u64,
    published: u64,
}

#[derive(Clone, Copy)]
struct Ticket {
    epoch: u64,
    read: u64,
}

fn ticket(state: &AppState, owner: &str, account: &ProviderAccountId) -> Option<Ticket> {
    let mut owners = state.sol_delegation_gate.quota.owners.lock();
    let entry = owners.get_mut(owner)?;
    if entry.account.as_ref() != Some(account) {
        return None;
    }
    entry.reads += 1;
    Some(Ticket {
        epoch: entry.epoch,
        read: entry.reads,
    })
}

fn publish(state: &AppState, owner: &str, ticket: Option<Ticket>, decision: &Decision) {
    let Some(ticket) = ticket else {
        return;
    };
    if let Some(entry) = state.sol_delegation_gate.quota.owners.lock().get_mut(owner)
        && entry.epoch == ticket.epoch
        && ticket.read >= entry.published
    {
        entry.published = ticket.read;
        entry.snapshot = Some(decision.snapshot.clone());
    }
}

pub(super) fn remember(state: &Arc<AppState>, owner: &str, account: &ProviderAccountId) {
    {
        let mut owners = state.sol_delegation_gate.quota.owners.lock();
        let entry = owners.entry(owner.to_owned()).or_default();
        if entry.account.as_ref() != Some(account) {
            entry.account = Some(account.clone());
            entry.epoch += 1;
            entry.snapshot = None;
        }
    }
    // Subscribe before the first gate read. Default-off sessions don't start
    // a usage observer; this observer never performs a Provider refresh.
    state.sol_delegation_gate.quota.observer.get_or_init(|| {
        let events = state.hub.subscribe();
        tokio::spawn(observe(Arc::downgrade(state), events));
    });
}

pub(super) fn unavailable(state: &AppState, owner: &str) {
    let mut owners = state.sol_delegation_gate.quota.owners.lock();
    let entry = owners.entry(owner.to_owned()).or_default();
    entry.account = None;
    entry.epoch += 1;
    entry.snapshot = Some(Decision::unavailable("No Codex account could be resolved.").snapshot);
}

pub(super) fn snapshot(state: &AppState, owner: &str) -> Option<GateSnapshot> {
    state
        .sol_delegation_gate
        .quota
        .owners
        .lock()
        .get(owner)?
        .snapshot
        .clone()
}

async fn interval(state: &AppState) -> i64 {
    state
        .usage
        .cached_view(|snapshot, _, _| snapshot.refresh_interval_ms)
        .await
}

pub(super) async fn check(state: &AppState, owner: &str, account: &ProviderAccountId) -> Decision {
    // Number each *read* (including a post-refresh re-read) rather than the
    // enclosing gate. A usage-change observer that starts later must not
    // install an older observation or an old account's result.
    let mut latest = None;
    let decision = read_with_refresh(
        || {
            latest = ticket(state, owner, account);
            read_one(&state.accounts, owner, account)
        },
        || refresh_one(&state.accounts, owner, account),
        crate::usage::now_ms,
        interval(state).await,
        state
            .service_config
            .get(&DELEGATION_CODEX_MIN_REMAINING_PERCENT),
    )
    .await;
    publish(state, owner, latest, &decision);
    decision
}

async fn observe(
    state: std::sync::Weak<AppState>,
    mut events: tokio::sync::broadcast::Receiver<Arc<crate::core::FanoutFrame>>,
) {
    use crate::core::Outbound;
    use tokio::sync::broadcast::error::RecvError;
    loop {
        let owner = match events.recv().await {
            Ok(frame) => match frame.outbound() {
                Outbound::AccountUsageChanged { owner_user_id } => Some(owner_user_id.clone()),
                _ => continue,
            },
            Err(RecvError::Lagged(_)) => None, // Re-read current snapshots, not lost events.
            Err(RecvError::Closed) => return,
        };
        let Some(state) = state.upgrade() else {
            return;
        };
        if *state.shutdown.borrow() {
            return;
        }
        update(&state, owner.as_deref()).await;
    }
}

async fn update(state: &AppState, owner: Option<&str>) {
    let accounts: Vec<_> = state
        .sol_delegation_gate
        .quota
        .owners
        .lock()
        .iter()
        .filter(|(key, _)| owner.is_none_or(|owner| owner == key.as_str()))
        .filter_map(|(owner, entry)| Some((owner.clone(), entry.account.clone()?)))
        .collect();
    let interval = interval(state).await;
    for (owner, account) in accounts {
        let ticket = ticket(state, &owner, &account);
        let read = read_one(&state.accounts, &owner, &account)
            .await
            .unwrap_or(Value::Null);
        let decision = evaluate(
            &read,
            crate::usage::now_ms(),
            interval,
            state
                .service_config
                .get(&DELEGATION_CODEX_MIN_REMAINING_PERCENT),
        );
        publish(state, &owner, ticket, &decision);
    }
}

#[cfg(test)]
mod tests;
