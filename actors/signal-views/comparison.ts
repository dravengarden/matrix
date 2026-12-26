import budgets from "./budgets";
import type { T_Dimensions } from "./contract.generated";
import { add, buildRank, count, newest, over, type Histogram } from "./histogram";

const policy = budgets.build_comparison;
export const dayMs: number = 86400000;

export function start(from: number, to: number): number {
  return Math.max(from, to - policy.window_days * dayMs);
}

export interface Build {
  readonly labels: T_Dimensions;
  readonly compared: Histogram;
  readonly current: boolean;
  readonly delivery_ratio: number | null;
  readonly complete: boolean;
}

function logFactorial(n: number): number {
  if (n < 20) {
    let sum = 0;
    for (let i = 2; i <= n; i++) sum += Math.log(i);
    return sum;
  }
  return n * Math.log(n) - n + 0.5 * Math.log(2 * Math.PI * n) + 1 / (12 * n) - 1 / (360 * n ** 3);
}

function choose(n: number, k: number): number {
  return logFactorial(n) - logFactorial(k) - logFactorial(n - k);
}

// One-sided Fisher tail. Only test shares already large enough to regress,
// so the sum runs away from the mode even for large histograms.
function fisher(a: number, n: number, b: number, m: number): number {
  const slow = a + b;
  let term = Math.exp(choose(n, a) + choose(m, b) - choose(n + m, slow));
  let sum = term;
  for (let i = a; i < Math.min(n, slow) && term > 0; i++) {
    term *= ((n - i) * (slow - i)) / ((i + 1) * (m + i + 1 - slow));
    sum += term;
    if (term < sum * 1e-12) break;
  }
  return Math.min(1, sum);
}

function regression(samples: Histogram, baseline: Histogram) {
  const n = count(samples);
  const m = count(baseline);
  return policy.over_ms.flatMap((edge) => {
    const a = over(samples, edge);
    const b = over(baseline, edge);
    if (
      a < policy.min_over_samples ||
      a / n - b / m < policy.min_share_increase ||
      a / n < policy.min_share_ratio * (b / m)
    )
      return [];
    const p = fisher(a, n, b, m);
    return p <= policy.max_p_value
      ? [{ over_ms: edge, samples: a, previous_samples: b, p_value: p }]
      : [];
  });
}

function compareCohort(group: readonly Build[]) {
  let baseline: Histogram = [];
  let previous = 0;
  return [...group]
    .sort((a, b) => Number(buildRank(a.labels.build) - buildRank(b.labels.build)))
    .flatMap((build) => {
      const { labels, delivery_ratio, compared } = build;
      const n = count(compared);
      const eligible =
        previous >= policy.min_baseline_builds &&
        count(baseline) >= policy.min_baseline_samples &&
        n >= policy.min_samples;
      const slower = eligible ? regression(compared, baseline) : [];
      const status = !eligible
        ? ("insufficient_evidence" as const)
        : slower.length > 0
          ? ("regression" as const)
          : ("no_change_detected" as const);
      const row = {
        labels,
        delivery_ratio,
        sample_count: n,
        previous_builds: previous,
        previous_sample_count: count(baseline),
        coverage_status:
          build.complete && delivery_ratio !== null && delivery_ratio >= budgets.min_delivery_ratio
            ? "valid"
            : "incomplete",
        slower,
      };
      if (slower.length === 0) {
        previous++;
        baseline = add(baseline, compared);
      }
      return build.current ? [{ status, row }] : [];
    });
}

function newGroup() {
  return new Array<Build>();
}
interface Regression {
  readonly labels: T_Dimensions;
  readonly coverage_status: string;
  readonly delivery_ratio: number | null;
  readonly sample_count: number;
  readonly previous_builds: number;
  readonly previous_sample_count: number;
  readonly slower: readonly {
    readonly over_ms: number;
    readonly samples: number;
    readonly previous_samples: number;
    readonly p_value: number;
  }[];
}
interface Projection {
  readonly build_comparison: {
    readonly from_ms: number;
    readonly regression: number;
    readonly insufficient_evidence: number;
    readonly no_change_detected: number;
  };
  readonly build_regressions: readonly Regression[];
  readonly omitted_build_regressions: number;
}
export function comparisons(
  builds: readonly Build[],
  from: number,
  filter: (labels: T_Dimensions) => boolean,
): Projection {
  const cohorts = new Map<string, ReturnType<typeof newGroup>>();
  for (const build of builds) {
    const l = build.labels;
    if (
      buildRank(l.build) === 0n ||
      build.compared.length !== 22 ||
      count(build.compared) === 0 ||
      policy.repeated_milestones.some((m) => m === l.operation + "/" + l.milestone)
    )
      continue;
    const key = JSON.stringify({ ...l, build: "" });
    const group = cohorts.get(key) ?? newGroup();
    group.push(build);
    cohorts.set(key, group);
  }
  const summary = { from_ms: from, regression: 0, no_change_detected: 0, insufficient_evidence: 0 };
  const rows = [...cohorts.values()].flatMap(compareCohort).flatMap(({ status, row }) => {
    if (!filter(row.labels)) return [];
    summary[status]++;
    return status === "regression" ? [row] : [];
  });
  rows.sort((a, b) => {
    const delta = Number(buildRank(b.labels.build) - buildRank(a.labels.build));
    if (delta !== 0) return delta;
    const pa = Math.min(...a.slower.map((s) => s.p_value));
    const pb = Math.min(...b.slower.map((s) => s.p_value));
    return pa === pb ? newest(a.labels, b.labels) : pa - pb;
  });
  return {
    build_comparison: summary,
    build_regressions: rows.slice(0, 6),
    omitted_build_regressions: Math.max(0, rows.length - 6),
  };
}
