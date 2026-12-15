//! Preview only. A request is demand, never a claim or a settlement.
use super::*;
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HardKind {
    UsdMicros,
    Tokens,
    Reviews,
    Concurrency,
    ToolRate,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sample {
    pub at: u64,
    pub stale: bool,
    pub used_percent: u8,
    pub window: String,
    pub pool: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BudgetDimension {
    HardReservable {
        kind: HardKind,
        limit: u64,
        settled: u64,
        held: u64,
        bound: Option<u64>,
    },
    ObservedWindow {
        sample: Option<Sample>,
        blocked_until: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Budget {
    pub pool: String,
    pub window: String,
    pub dimension: BudgetDimension,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Demand {
    pub pool: String,
    pub window: String,
    pub kind: HardKind,
    pub bound: u64,
    pub checked_total: u64,
}
pub fn usd_micros(units: u64, micros_per_million: u64) -> Result<u64, Refusal> {
    let rounded = (u128::from(units) * u128::from(micros_per_million)).div_ceil(1_000_000);
    if rounded > u128::from(u64::MAX) {
        return Err(Refusal::Budget);
    }
    Ok(rounded as u64)
}
pub fn preview(policy: &CallPolicy, budgets: &[Budget], now: u64) -> Result<Vec<Demand>, Refusal> {
    preview_with_limits(policy, budgets, now, &EffectivePolicy::default())
}

pub(super) fn preview_with_limits(
    policy: &CallPolicy,
    budgets: &[Budget],
    now: u64,
    maximum: &EffectivePolicy,
) -> Result<Vec<Demand>, Refusal> {
    let gated =
        policy.defer_above_used_percent.is_some() || policy.remaining_floor_percent.is_some();
    // Normalize before checking any bound. A conflicting duplicate must
    // refuse even when its first occurrence would have deferred the job.
    let mut dimensions = std::collections::BTreeMap::new();
    for b in budgets {
        if b.pool.is_empty() || b.window.is_empty() {
            return Err(Refusal::Budget);
        }
        let kind = match &b.dimension {
            BudgetDimension::HardReservable { kind, .. } => Some(kind),
            BudgetDimension::ObservedWindow { .. } => None,
        };
        if dimensions
            .insert((&b.pool, &b.window, kind), &b.dimension)
            .is_some_and(|old| old != &b.dimension)
        {
            return Err(Refusal::Budget);
        }
    }
    let mut result = vec![];
    let mut observed = BTreeSet::new();
    let mut slots = BTreeSet::new();
    let mut quota = false;
    let mut unknown = false;
    for ((pool, window, _), dimension) in dimensions {
        match dimension {
            BudgetDimension::HardReservable {
                kind,
                limit,
                settled,
                held,
                bound,
            } => {
                let used = settled.checked_add(*held).ok_or(Refusal::Budget)?;
                if used > *limit {
                    return Err(Refusal::Budget);
                }
                let Some(bound) = *bound else {
                    unknown = true;
                    continue;
                };
                let checked_total = used
                    .checked_add(bound)
                    .filter(|total| total <= limit)
                    .ok_or(Refusal::Budget)?;
                if *kind == HardKind::Concurrency && bound > 0 {
                    slots.insert(pool);
                }
                result.push(Demand {
                    pool: pool.clone(),
                    window: window.clone(),
                    kind: kind.clone(),
                    bound,
                    checked_total,
                });
            }
            BudgetDimension::ObservedWindow {
                sample,
                blocked_until,
            } => {
                observed.insert(pool);
                quota |= now < *blocked_until
                    || gated
                        && sample.as_ref().is_none_or(|s| {
                            s.stale
                                || &s.pool != pool
                                || &s.window != window
                                || s.used_percent > 100
                                || now.checked_sub(s.at).is_none_or(|age| {
                                    age > policy.max_age_seconds.unwrap_or(900).min(900)
                                })
                                || policy
                                    .defer_above_used_percent
                                    .is_some_and(|p| s.used_percent >= p)
                                || policy
                                    .remaining_floor_percent
                                    .is_some_and(|p| 100 - s.used_percent <= p)
                        });
            }
        }
    }
    if !observed.is_subset(&slots) {
        return Err(Refusal::Budget);
    }
    enforce_limits(maximum, &result)?;
    if unknown {
        return Err(Refusal::UnknownBound);
    }
    if quota || gated && observed.is_empty() {
        return Err(Refusal::Quota);
    }
    Ok(result)
}

fn enforce_limits(policy: &EffectivePolicy, demand: &[Demand]) -> Result<(), Refusal> {
    let mut missing = false;
    for (kind, limit) in [
        (HardKind::UsdMicros, policy.spend_micros),
        (HardKind::Concurrency, policy.concurrency.map(u64::from)),
    ] {
        if let Some(cap) = limit {
            let mut found = false;
            for d in demand.iter().filter(|d| d.kind == kind) {
                found = true;
                if d.checked_total > cap || kind == HardKind::Concurrency && d.bound == 0 {
                    return Err(Refusal::Budget);
                }
            }
            missing |= !found;
        }
    }
    if missing {
        return Err(Refusal::UnknownBound);
    }
    Ok(())
}
