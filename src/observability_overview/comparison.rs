//! Compares each build with the pooled earlier builds of the same cohort.
//! `tools/frontend-performance-report.ts` applies the same rule to the closed
//! daily reports; both read `production.build_comparison` of the budget
//! contract (the tool through a parity test) and the same fixture.
use super::*;

/// Rows of one overview response, before its byte budget.
const MAX_REGRESSIONS: usize = 6;

#[derive(Deserialize)]
pub(super) struct Policy {
    pub(super) window_days: i64,
    over_ms: Vec<f64>,
    min_samples: u64,
    min_baseline_samples: u64,
    min_baseline_builds: usize,
    min_over_samples: u64,
    min_share_increase: f64,
    min_share_ratio: f64,
    max_p_value: f64,
    /// `operation/milestone` pairs that repeat another milestone's samples.
    repeated_milestones: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ComparisonStatus {
    Regression,
    NoChangeDetected,
    InsufficientEvidence,
}

/// One build's samples in one cohort, inside the comparison window.
#[derive(Clone, Debug)]
pub(super) struct BuildSamples {
    pub(super) labels: Labels,
    pub(super) histogram: Histogram,
    /// Seen on the last day of the window. Older builds are only a baseline.
    pub(super) current: bool,
    pub(super) delivery_ratio: Option<f64>,
    pub(super) complete: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct SlowShare {
    pub(super) over_ms: f64,
    samples: u64,
    previous_samples: u64,
    p_value: f64,
    #[serde(skip)]
    pub(super) regressed: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct BuildComparison {
    #[serde(flatten)]
    pub(super) labels: Labels,
    #[serde(skip)]
    pub(super) status: ComparisonStatus,
    /// Low delivery does not hide a regression; it marks its evidence.
    coverage_status: CoverageStatus,
    delivery_ratio: Option<f64>,
    sample_count: u64,
    previous_builds: usize,
    previous_sample_count: u64,
    /// Only the bounds whose share of slower samples grew.
    pub(super) slower: Vec<SlowShare>,
}

/// Stirling's series; exact sums below 20 keep small tables precise.
fn ln_factorial(n: u64) -> f64 {
    if n < 20 {
        return (2..=n).map(|k| (k as f64).ln()).sum();
    }
    let x = n as f64;
    x * x.ln() - x + 0.5 * (std::f64::consts::TAU * x).ln() + 1. / (12. * x)
        - 1. / (360. * x.powi(3))
}

fn ln_choose(n: u64, k: u64) -> f64 {
    ln_factorial(n) - ln_factorial(k) - ln_factorial(n - k)
}

/// One-sided Fisher exact test: the chance of at least `over` slow samples
/// among `count` if both sides shared one slow share.
fn fisher_p(over: u64, count: u64, previous_over: u64, previous_count: u64) -> f64 {
    let slow = over + previous_over;
    let mut term = (ln_choose(count, over) + ln_choose(previous_count, previous_over)
        - ln_choose(count + previous_count, slow))
    .exp();
    let mut total = term;
    for x in over..count.min(slow) {
        term *= (count - x) as f64 * (slow - x) as f64
            / ((x + 1) as f64 * (previous_count + x + 1 - slow) as f64);
        total += term;
        if term < total * 1e-12 {
            break;
        }
    }
    total.min(1.)
}

fn slow_share(policy: &Policy, edge: f64, samples: &Histogram, baseline: &Histogram) -> SlowShare {
    let (count, previous_count) = (samples.count(), baseline.count());
    let (over, previous_over) = (samples.count_over(edge), baseline.count_over(edge));
    let share = over as f64 / count as f64;
    let previous_share = previous_over as f64 / previous_count as f64;
    let p_value = fisher_p(over, count, previous_over, previous_count);
    SlowShare {
        over_ms: edge,
        samples: over,
        previous_samples: previous_over,
        p_value,
        regressed: over >= policy.min_over_samples
            && share - previous_share >= policy.min_share_increase
            && share >= policy.min_share_ratio * previous_share
            && p_value <= policy.max_p_value,
    }
}

/// Judge one cohort's builds from the oldest to the newest. A build that
/// regressed never joins the baseline, so the builds after it stay flagged
/// until they recover or the window has moved past the earlier ones.
fn compare_cohort(policy: &Policy, mut builds: Vec<BuildSamples>) -> Vec<BuildComparison> {
    builds.sort_by_key(|build| build.labels.build_rank());
    let mut baseline: Option<Histogram> = None;
    let mut previous_builds = 0;
    let mut result = Vec::new();
    for build in builds {
        let samples = &build.histogram;
        let previous = baseline
            .as_ref()
            .filter(|_| previous_builds >= policy.min_baseline_builds)
            .filter(|baseline| baseline.count() >= policy.min_baseline_samples)
            .filter(|_| samples.count() >= policy.min_samples);
        let slower: Vec<_> = previous.map_or_else(Vec::new, |baseline| {
            policy
                .over_ms
                .iter()
                .map(|edge| slow_share(policy, *edge, samples, baseline))
                .filter(|share| share.regressed)
                .collect()
        });
        let status = match (previous.is_some(), slower.is_empty()) {
            (false, _) => ComparisonStatus::InsufficientEvidence,
            (true, true) => ComparisonStatus::NoChangeDetected,
            (true, false) => ComparisonStatus::Regression,
        };
        let covered = build.complete
            && build
                .delivery_ratio
                .is_some_and(|ratio| ratio >= BUDGETS.min_delivery_ratio);
        if build.current {
            result.push(BuildComparison {
                labels: build.labels,
                status,
                coverage_status: if covered {
                    CoverageStatus::Valid
                } else {
                    CoverageStatus::Incomplete
                },
                delivery_ratio: build.delivery_ratio,
                sample_count: samples.count(),
                previous_builds,
                previous_sample_count: baseline.as_ref().map_or(0, Histogram::count),
                slower,
            });
        }
        if status != ComparisonStatus::Regression {
            previous_builds += 1;
            match &mut baseline {
                Some(baseline) => {
                    baseline.add(samples);
                }
                None => baseline = Some(build.histogram),
            }
        }
    }
    result
}

/// Cohorts are every closed label except the build. Unknown builds have no
/// order and legacy histograms have other bounds, so neither is compared.
pub(super) fn compare_builds(builds: impl Iterator<Item = BuildSamples>) -> Vec<BuildComparison> {
    let policy = &BUDGETS.build_comparison;
    let mut cohorts = BTreeMap::<Labels, Vec<BuildSamples>>::new();
    for build in builds {
        let labels = &build.labels;
        let milestone = format!("{}/{}", labels.operation, labels.milestone);
        if labels.build_rank() == 0
            || !build.histogram.modern
            || build.histogram.count() == 0
            || policy.repeated_milestones.contains(&milestone)
        {
            continue;
        }
        let mut cohort = labels.clone();
        cohort.build.clear();
        cohorts.entry(cohort).or_default().push(build);
    }
    cohorts
        .into_values()
        .flat_map(|builds| compare_cohort(policy, builds))
        .collect()
}

/// The start of the comparison window and of its last day, for a range.
pub(super) fn window(range: &ResolvedTimeRange) -> (i64, i64) {
    let from = range.to_ms - BUDGETS.build_comparison.window_days * DAY_MS;
    (from.max(range.from_ms), range.to_ms - DAY_MS)
}

/// The bounded projection of one filtered view: counts and the regressions,
/// the newest build first and the least likely chance result first within it.
pub(super) fn project(
    comparisons: &[BuildComparison],
    filters: &OverviewFilters,
    range: &ResolvedTimeRange,
) -> (Value, Vec<BuildComparison>, usize) {
    let mut counts = [0_usize; 3];
    let mut regressions = Vec::new();
    for comparison in comparisons {
        let labels = &comparison.labels;
        if !filters.population_matches(labels.surface, labels.engine)
            || !matches_pre_cap(filters, labels)
            || !query::matches(&filters.milestone, labels.milestone)
        {
            continue;
        }
        counts[comparison.status as usize] += 1;
        if comparison.status == ComparisonStatus::Regression {
            regressions.push(comparison.clone());
        }
    }
    let chance = |comparison: &BuildComparison| {
        comparison
            .slower
            .iter()
            .map(|share| share.p_value)
            .fold(1., f64::min)
    };
    regressions.sort_by(|a, b| {
        (b.labels.build_rank().cmp(&a.labels.build_rank()))
            .then_with(|| chance(a).total_cmp(&chance(b)))
            .then_with(|| a.labels.cmp(&b.labels))
    });
    let omitted = regressions.len().saturating_sub(MAX_REGRESSIONS);
    regressions.truncate(MAX_REGRESSIONS);
    let summary = json!({
        "from_ms": window(range).0,
        "regression": counts[ComparisonStatus::Regression as usize],
        "no_change_detected": counts[ComparisonStatus::NoChangeDetected as usize],
        "insufficient_evidence": counts[ComparisonStatus::InsufficientEvidence as usize],
    });
    (summary, regressions, omitted)
}
