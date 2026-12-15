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
}
pub fn usd_micros(units: u64, micros_per_million: u64) -> Result<u64, Refusal> {
    let rounded = (u128::from(units) * u128::from(micros_per_million)).div_ceil(1_000_000);
    if rounded > u128::from(u64::MAX) {
        return Err(Refusal::Budget);
    }
    Ok(rounded as u64)
}
pub fn preview(policy: &CallPolicy, budgets: &[Budget], now: u64) -> Result<Vec<Demand>, Refusal> {
    let gated =
        policy.defer_above_used_percent.is_some() || policy.remaining_floor_percent.is_some();
    let mut seen = std::collections::BTreeMap::new();
    let mut result = vec![];
    let mut observed = BTreeSet::new();
    let mut slots = BTreeSet::new();
    for b in budgets {
        if b.pool.is_empty() || b.window.is_empty() {
            return Err(Refusal::Budget);
        }
        let kind = match &b.dimension {
            BudgetDimension::HardReservable { kind, .. } => Some(kind),
            _ => None,
        };
        if let Some(old) = seen.insert((&b.pool, &b.window, kind), &b.dimension) {
            if old != &b.dimension {
                return Err(Refusal::Budget);
            }
            continue;
        }
        match &b.dimension {
            BudgetDimension::HardReservable {
                kind,
                limit,
                settled,
                held,
                bound,
            } => {
                let bound = bound.ok_or(Refusal::UnknownBound)?;
                if settled
                    .checked_add(*held)
                    .and_then(|n| n.checked_add(bound))
                    .is_none_or(|n| n > *limit)
                {
                    return Err(Refusal::Budget);
                }
                if *kind == HardKind::Concurrency && bound > 0 {
                    slots.insert(&b.pool);
                }
                result.push(Demand {
                    pool: b.pool.clone(),
                    window: b.window.clone(),
                    kind: kind.clone(),
                    bound,
                });
            }
            BudgetDimension::ObservedWindow {
                sample,
                blocked_until,
            } => {
                observed.insert(&b.pool);
                if now < *blocked_until {
                    return Err(Refusal::Quota);
                }
                if !gated {
                    continue;
                }
                let s = sample.as_ref().ok_or(Refusal::Quota)?;
                if s.stale
                    || s.pool != b.pool
                    || s.window != b.window
                    || s.used_percent > 100
                    || now
                        .checked_sub(s.at)
                        .is_none_or(|age| age > policy.max_age_seconds.unwrap_or(900).min(900))
                    || policy
                        .defer_above_used_percent
                        .is_some_and(|p| s.used_percent >= p)
                    || policy
                        .remaining_floor_percent
                        .is_some_and(|p| 100 - s.used_percent <= p)
                {
                    return Err(Refusal::Quota);
                }
            }
        }
    }
    if gated && observed.is_empty() {
        return Err(Refusal::Quota);
    }
    if !observed.is_subset(&slots) {
        return Err(Refusal::Budget);
    }
    Ok(result)
}

pub(super) fn enforce_limits(
    policy: &EffectivePolicy,
    demand: &[Demand],
    stage: Stage,
) -> Result<(), Refusal> {
    if stage == Stage::Definition {
        return Ok(());
    }
    for (kind, limit) in [
        (HardKind::UsdMicros, policy.spend_micros),
        (HardKind::Concurrency, policy.concurrency.map(u64::from)),
    ] {
        if let Some(cap) = limit {
            let mut bounds = demand.iter().filter(|d| d.kind == kind).map(|d| d.bound);
            let first = bounds.next().ok_or(Refusal::UnknownBound)?;
            if first > cap
                || bounds.any(|bound| bound > cap)
                || kind == HardKind::Concurrency && first == 0
            {
                return Err(Refusal::Budget);
            }
        }
    }
    Ok(())
}
