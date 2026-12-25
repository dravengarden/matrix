//! Production budgets: which cohort a row is judged in, and its verdict.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum BudgetStatus {
    Pass,
    Warn,
    Breach,
    InsufficientSamples,
    Incomplete,
    Observed,
}

impl BudgetStatus {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::Breach => "breach",
            Self::InsufficientSamples => "insufficient_samples",
            Self::Incomplete => "incomplete",
            Self::Observed => "observed",
        }
    }
}

#[derive(Deserialize)]
struct BudgetContract {
    production: ProductionBudgets,
}
#[derive(Deserialize)]
pub(super) struct ProductionBudgets {
    /// The Blink cohort of `duration_slos`.
    population: BudgetPopulation,
    pub(super) min_samples: u64,
    pub(super) min_delivery_ratio: f64,
    duration_slos: Vec<DurationBudget>,
    webkit_cohorts: Vec<CohortBudgets>,
    pub(super) build_comparison: comparison::Policy,
}
#[derive(Deserialize)]
struct BudgetPopulation {
    surface: String,
    engine: String,
}
#[derive(Deserialize)]
struct CohortBudgets {
    population: BudgetPopulation,
    duration_slos: Vec<DurationBudget>,
}
#[derive(Deserialize)]
pub(super) struct DurationBudget {
    pub(super) id: String,
    operation: String,
    milestone: String,
    source: String,
    pub(super) pass_p95_ms: f64,
    warn_p95_ms: Option<f64>,
    pub(super) breach_p95_ms: Option<f64>,
    pub(super) recurring_over_ms: Option<f64>,
    recurring_count: Option<u64>,
    #[serde(default)]
    kinds: Vec<String>,
}

pub(super) static BUDGETS: LazyLock<ProductionBudgets> = LazyLock::new(|| {
    serde_json::from_str::<BudgetContract>(include_str!(
        "../../contracts/frontend-performance-budgets.json"
    ))
    .expect("validated frontend performance budget contract")
    .production
});

/// Every surface and engine has budgets of its own. A cohort without any is
/// only observed; it never borrows the limits of another one.
fn cohort_budgets(labels: &Labels) -> Option<&'static [DurationBudget]> {
    let platform = match labels.surface {
        "desktop" => matches!(labels.platform, "web" | "macos"),
        _ => matches!(labels.platform, "ios" | "web" | "macos"),
    };
    let matches = |population: &BudgetPopulation| {
        platform && population.surface == labels.surface && population.engine == labels.engine
    };
    if matches(&BUDGETS.population) {
        return Some(&BUDGETS.duration_slos);
    }
    BUDGETS
        .webkit_cohorts
        .iter()
        .find(|cohort| matches(&cohort.population))
        .map(|cohort| cohort.duration_slos.as_slice())
}

pub(super) fn budget(labels: &Labels) -> Option<&'static DurationBudget> {
    if labels.outcome != "completed" {
        return None;
    }
    cohort_budgets(labels)?.iter().find(|budget| {
        budget.operation == labels.operation
            && budget.milestone == labels.milestone
            && budget.source == labels.source
            && (budget.kinds.is_empty()
                || labels.context.get("kind").is_some_and(|kind| {
                    budget.kinds.iter().any(|allowed| allowed.as_str() == *kind)
                }))
    })
}

/// What the delivered samples prove on their own when coverage is incomplete.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Certainty {
    /// Retries were merged without a conflict, so no sample counts twice.
    pub(super) consistent: bool,
    /// The most samples that can be missing from the read part of the window.
    /// None when the read itself stopped early or rejected records.
    pub(super) unseen: Option<u64>,
}

/// Other samples can only add to a count of slow ones, so this does not
/// depend on coverage or on a minimum sample count.
fn recurring_breach(budget: &DurationBudget, histogram: &Histogram) -> bool {
    match (budget.recurring_over_ms, budget.recurring_count) {
        (Some(edge), Some(count)) => histogram.count_over(edge) >= count,
        _ => false,
    }
}

/// The p95 stays over the limit even if every missing sample was fast.
fn p95_breach_despite_unseen(budget: &DurationBudget, histogram: &Histogram, unseen: u64) -> bool {
    let Some(edge) = budget.breach_p95_ms else {
        return false;
    };
    let total = histogram.count() + unseen;
    let within = total - histogram.count_over(edge);
    histogram.count() >= BUDGETS.min_samples && within < (total * 95).div_ceil(100)
}

pub(super) fn budget_verdict(
    budget: Option<&DurationBudget>,
    histogram: &Histogram,
    coverage: CoverageStatus,
    certainty: Certainty,
) -> BudgetStatus {
    let Some(budget) = budget else {
        return BudgetStatus::Observed;
    };
    if certainty.consistent && recurring_breach(budget, histogram) {
        return BudgetStatus::Breach;
    }
    if coverage != CoverageStatus::Valid {
        let certain = certainty.consistent
            && certainty
                .unseen
                .is_some_and(|unseen| p95_breach_despite_unseen(budget, histogram, unseen));
        return if certain {
            BudgetStatus::Breach
        } else {
            BudgetStatus::Incomplete
        };
    }
    if histogram.count() < BUDGETS.min_samples {
        return BudgetStatus::InsufficientSamples;
    }
    let p95 = histogram.percentile(95).unwrap_or(f64::INFINITY);
    let over = budget
        .recurring_over_ms
        .map_or(0, |edge| histogram.count_over(edge));
    if budget.breach_p95_ms.is_some_and(|edge| p95 > edge) {
        BudgetStatus::Breach
    } else if p95 > budget.pass_p95_ms
        || budget.warn_p95_ms.is_some_and(|edge| p95 > edge)
        || over > 0
    {
        BudgetStatus::Warn
    } else {
        BudgetStatus::Pass
    }
}
