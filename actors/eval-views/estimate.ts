import type { T_Metric, T_Seed, T_Total, T_Unit } from "./contract.generated";
import {
  bootstrap,
  difference,
  histogram,
  quantile,
  ratio,
  sum,
  unavailable,
  type Estimate,
  type Ratio,
  type Unit,
} from "./statistics";

export type Cell = {
  readonly units: readonly Unit[];
  readonly events: number;
  readonly missing: number;
  readonly excluded: number;
  readonly seed?: T_Seed;
};
export const empty: Cell = { units: [], events: 0, missing: 0, excluded: 0 };

export function merge(cells: readonly Cell[]): Cell {
  const units = new Map<number, Unit>();
  for (const cell of cells)
    for (const u of cell.units) {
      const prev = units.get(u.key);
      units.set(u.key, {
        key: u.key,
        numerator: (prev?.numerator ?? 0) + u.numerator,
        denominator: (prev?.denominator ?? 0) + u.denominator,
        bins: [...(prev?.bins ?? []), ...(u.bins ?? [])],
      });
    }
  const seed = cells[0]?.seed;
  return {
    units: [...units.values()],
    events: sum(cells.map((c) => c.events)),
    missing: sum(cells.map((c) => c.missing)),
    excluded: sum(cells.map((c) => c.excluded)),
    ...(seed === undefined ? {} : { seed }),
  };
}
export function unique(units: readonly T_Unit[]): boolean {
  return new Set(units.map((u) => u.key)).size === units.length;
}
export function level(m: T_Metric): number {
  return (m.quantile ?? 0) / (m.scale ?? 0);
}
function eligible(m: T_Metric, u: Unit): boolean {
  return m.statistic === "quantile" ? u.bins?.some((b) => b.count > 0) === true : u.denominator > 0;
}
export function point(m: T_Metric, cell: Cell): number | null {
  if (m.statistic === "quantile") return quantile(histogram(cell.units), level(m));
  const den =
    m.statistic === "mean_per_unit"
      ? cell.units.filter((u) => eligible(m, u)).length
      : sum(cell.units.map((u) => u.denominator));
  return den > 0 ? sum(cell.units.map((u) => u.numerator)) / den : null;
}
function seedOf(seed: T_Seed): bigint {
  return BigInt(seed.lo) + (BigInt(seed.hi) << 32n);
}
export function budget(remaining: number): Budget {
  let points = 0,
    invalid = remaining > 262144;
  const exhausted = new Set<string>();
  return {
    reject: () => {
      invalid = true;
    },
    valid: () => !invalid,
    exhaust: (id: string) => {
      exhausted.add(id);
    },
    charge: (id: string, n: number) => {
      if (n > remaining - points) {
        exhausted.add(id);
        return false;
      }
      points += n;
      return true;
    },
    body: () => ({ points, exhausted: [...exhausted].sort() }),
  };
}
export type Budget = {
  readonly reject: () => void;
  readonly valid: () => boolean;
  readonly charge: (id: string, n: number) => boolean;
  readonly exhaust: (id: string) => void;
  readonly body: () => { readonly points: number; readonly exhausted: readonly string[] };
};
function change(e: Estimate): {
  readonly estimate: number | null;
  readonly ci: readonly number[] | null;
  readonly ci_unavailable: string | null;
} {
  return { estimate: e.estimate, ci: e.ci, ci_unavailable: e.reason };
}
type Summary = ReturnType<typeof change> & {
  readonly ci_method: string | null;
  readonly n_units: number;
  readonly n_events: number;
  readonly excluded: { readonly no_session_identity: number; readonly measure_absent: number };
};
function estimate(
  m: T_Metric,
  cell: Cell | null,
  b: Budget,
): { readonly summary: Summary; readonly fitted: Ratio | null } {
  const units = cell?.units ?? [],
    n = units.filter((u) => eligible(m, u)).length;
  const p = cell === null ? null : point(m, cell);
  let result: Estimate = { estimate: p, ci: null, reason: "insufficient_units" };
  let fitted: Ratio | null = null;
  if (cell === null) {
    b.exhaust(m.id);
    result = unavailable("budget_exhausted");
  } else if (p === null) result = unavailable("no_exposure");
  else if (n >= m.min_units) {
    if (m.statistic === "quantile") {
      if (n >= 2) {
        if (!b.charge(m.id, n)) result = unavailable("budget_exhausted");
        else if (cell.seed === undefined) b.reject();
        else result = bootstrap(units, null, level(m), seedOf(cell.seed)).absolute;
      }
    } else {
      fitted = ratio(
        units.filter((u) => u.denominator > 0 || u.numerator !== 0),
        m.statistic,
      );
      result = fitted.summary;
    }
  }
  const method =
    m.statistic === "quantile"
      ? "cluster_bootstrap"
      : m.statistic === "proportion"
        ? "delta_logit"
        : "delta";
  const summary = {
    ...change(result),
    ci_method: result.ci === null ? null : method,
    n_units: n,
    n_events: cell?.events ?? 0,
    excluded: { no_session_identity: cell?.excluded ?? 0, measure_absent: cell?.missing ?? 0 },
  };
  return { summary, fitted };
}
function compare(
  m: T_Metric,
  a: T_Total,
  c: T_Total,
  seed: T_Seed | undefined,
  b: Budget,
  currentFirst = false,
): {
  readonly a: Summary;
  readonly b: Summary;
  readonly shared_units: number | null;
  readonly observational: boolean;
  readonly difference: ReturnType<typeof change>;
  readonly relative: ReturnType<typeof change>;
} {
  const first = currentFirst ? estimate(m, c, b) : estimate(m, a, b);
  const second = currentFirst ? estimate(m, a, b) : estimate(m, c, b);
  const left = currentFirst ? second : first,
    right = currentFirst ? first : second;
  const keys = new Set(a?.units.filter((u) => eligible(m, u)).map((u) => u.key));
  const shared =
    a === null || c === null
      ? null
      : c.units.filter((u) => eligible(m, u) && keys.has(u.key)).length;
  const x = left.summary,
    y = right.summary;
  const base = { a: x, b: y, shared_units: shared, observational: true };
  if (left.fitted !== null && right.fitted !== null) {
    const diff = difference(left.fitted, right.fitted);
    return { ...base, difference: change(diff.absolute), relative: change(diff.relative) };
  }
  if (x.ci !== null && y.ci !== null && a !== null && c !== null) {
    const n = x.n_units + y.n_units - (shared ?? 0);
    if (!b.charge(m.id, n)) {
      const none = change(unavailable("budget_exhausted"));
      return { ...base, difference: none, relative: none };
    }
    if (seed === undefined) b.reject();
    else {
      const diff = bootstrap(a.units, c.units, level(m), seedOf(seed));
      return { ...base, difference: change(diff.absolute), relative: change(diff.relative) };
    }
  }
  const reason = x.ci_unavailable ?? y.ci_unavailable;
  const nonpositive =
    x.estimate !== null && y.estimate !== null && (x.estimate <= 0 || y.estimate <= 0);
  return {
    ...base,
    difference: {
      estimate: x.estimate === null || y.estimate === null ? null : y.estimate - x.estimate,
      ci: null,
      ci_unavailable: reason,
    },
    relative: {
      estimate:
        x.estimate === null || y.estimate === null || nonpositive
          ? null
          : y.estimate / x.estimate - 1,
      ci: null,
      ci_unavailable: nonpositive ? "nonpositive_baseline" : reason,
    },
  };
}
export { estimate, compare };
