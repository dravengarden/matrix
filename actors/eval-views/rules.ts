import {
  decodeAnswer,
  Refusal,
  type T_Answer,
  type T_Command,
  type T_Fact,
  type T_Metric,
  type T_MaybeCell,
  type T_Health,
  type T_Drill,
  type T_SeriesQuery,
  type T_Overview,
  type T_Buckets,
} from "./contract.generated";
import {
  budget,
  compare,
  empty,
  estimate,
  level,
  merge,
  point,
  unique,
  type Budget,
  type Cell,
} from "./estimate";
import { histogram, quantile, sum } from "./statistics";
import { design, normalPrior, betaPrior } from "./shrink";
import { laney, xmr } from "./charts";

function order(a: string | null, b: string | null): number {
  if (a === b) return 0;
  if (a === null) return -1;
  if (b === null) return 1;
  // Rust compares UTF-8 bytes, which preserves Unicode scalar order.
  const left = Array.from(a),
    right = Array.from(b);
  for (const [i, ch] of left.entries()) {
    const other = right[i];
    if (other === undefined) return 1;
    if (ch !== other) return (ch.codePointAt(0) ?? 0) - (other.codePointAt(0) ?? 0);
  }
  return -1;
}
function valid(f: T_Fact): boolean {
  const metric = (m: T_Metric) =>
    m.statistic === "quantile"
      ? level(m) > 0 && level(m) < 1
      : m.quantile === undefined && m.scale === undefined;
  const cell = (c: T_MaybeCell) => c === null || unique(c.units);
  const buckets = (rows: T_Buckets) =>
    rows.every((r) => cell(r.cell)) && new Set(rows.map((r) => r.at)).size === rows.length;
  switch (f.tag) {
    case "compare":
      return metric(f.metric) && cell(f.a.cell) && cell(f.b.cell);
    case "drilldown":
      return (
        metric(f.metric) &&
        f.strata.every((r) => cell(r.cell)) &&
        new Set(f.strata.map((s) => s.value)).size === f.strata.length
      );
    case "health":
      return true;
    case "overview":
      return (
        f.previous.to_ms > f.previous.from_ms &&
        f.scores.every(
          (s) =>
            metric(s.metric) &&
            cell(s.current.cell) &&
            cell(s.previous.cell) &&
            (s.sparkline === undefined || buckets(s.sparkline)),
        )
      );
    case "metric": {
      const groups = f.groups ?? [];
      return (
        metric(f.metric) &&
        cell(f.total.cell) &&
        f.step > 0 &&
        f.window.to_ms > f.window.from_ms &&
        Math.ceil((f.window.to_ms - f.window.from_ms) / f.step) <= 4096 &&
        (f.by || groups.every((g) => g.value === null)) &&
        new Set(groups.map((g) => g.value)).size === groups.length &&
        groups.every(
          (g) =>
            buckets(g.buckets) &&
            g.buckets.every(
              (r) =>
                r.at >= f.window.from_ms &&
                r.at < f.window.to_ms &&
                (r.at - f.window.from_ms) % f.step === 0,
            ),
        ) &&
        (f.control === undefined ||
          f.control === null ||
          (buckets(f.control.previous) && buckets(f.control.current)))
      );
    }
  }
}
function health(f: T_Health, now: number) {
  const lanes = Map.groupBy(f.lanes, (r) => JSON.stringify([r.lane, r.family]));
  const summaries = [];
  for (const group of lanes.values()) {
    const first = group[0];
    if (first === undefined) continue;
    const lag = group.flatMap((r) =>
      r.lag_ms === null ? [] : [r.lag_ms === 0 ? 0 : BigInt(Math.abs(r.lag_ms)).toString(2).length],
    );
    summaries.push({
      lane: first.lane,
      family: first.family,
      lag,
      emitted: sum(group.map((r) => Math.abs(r.emitted))),
      dropped: sum(group.map((r) => Math.abs(r.dropped))),
    });
  }
  const rows = summaries.sort((a, b) =>
    a.lane === b.lane ? order(a.family, b.family) : order(a.lane, b.lane),
  );
  const capture = rows.filter((r) => r.lane === "capture");
  return {
    schema: "matrix.evals.health/v1",
    lanes_24h: rows.map(({ lag, ...rest }) => {
      const bins = histogram([
        { key: 0, numerator: 0, denominator: 0, bins: lag.map((bits) => ({ bits, count: 1 })) },
      ]);
      return { ...rest, lag_ms_p95: quantile(bins, 0.95) };
    }),
    projectors: f.projectors.map(({ updated_at_ms, ...rest }) => ({
      ...rest,
      cursor_age_ms: Math.max(0, now - updated_at_ms),
    })),
    capture: {
      emitted_total: f.emitted,
      dropped_total: f.dropped,
      emitted_24h: sum(capture.map((r) => r.emitted)),
      dropped_24h: sum(capture.map((r) => r.dropped)),
    },
    oldest_unsent_age_ms: f.oldest === null ? null : Math.max(0, now - f.oldest),
  };
}
function counts(c: Cell): readonly [number, number] {
  return [sum(c.units.map((u) => u.numerator)), sum(c.units.map((u) => u.denominator))];
}
function drill(f: T_Drill, b: Budget) {
  const entries = f.strata.map(({ value, cell }) => ({
    value,
    ...estimate(f.metric, cell, b),
    counts: counts(cell),
  }));
  const stat = f.metric.statistic;
  const total = sum(entries.map((r) => r.counts[1])),
    mean = sum(entries.map((r) => r.counts[0])) / total;
  const sign = f.direction === "lower_is_better" ? 1 : -1;
  const excess = entries.map(({ counts: [y, n] }) =>
    (stat === "proportion" || stat === "ratio") && f.direction !== "neutral" && total > 0
      ? Math.max(0, (y - mean * n) * sign)
      : 0,
  );
  const all = sum(excess);
  const fit =
    stat === "quantile"
      ? null
      : stat === "proportion"
        ? betaPrior(
            entries.map(({ counts: [y, n], fitted }) => {
              const se = fitted?.standard_error ?? null;
              return [y, fitted === null ? 0 : n, design(y, n, se === null ? null : se * se)];
            }),
          )
        : normalPrior(
            entries.map(({ summary, fitted }) => [
              summary.estimate ?? 0,
              summary.ci === null ? null : (fitted?.standard_error ?? null),
            ]),
          );
  const rows = entries.map(({ value, summary }, i) => {
    const shrunk = fit?.shrunk?.[i] ?? null;
    const { estimate, ci, ci_unavailable, n_units, n_events } = summary;
    return {
      value,
      estimate,
      ci,
      ci_unavailable,
      n_units,
      n_events,
      shrunk,
      shrunk_unavailable: shrunk === null ? "eb_unsupported" : null,
      excess_share: all > 0 ? (excess[i] ?? 0) / all : null,
    };
  });
  rows.sort((a, b) =>
    a.excess_share !== b.excess_share
      ? (b.excess_share ?? -1) - (a.excess_share ?? -1)
      : a.n_events !== b.n_events
        ? b.n_events - a.n_events
        : order(a.value, b.value),
  );
  return { schema: "matrix.evals.drilldown/v1", rows, budget: b.body() };
}
function control(f: T_SeriesQuery, b: Budget) {
  const data = f.control;
  const none = (reason: string | null) => ({ control: null, control_unavailable: reason });
  if (data === undefined) return none(null);
  if (data === null) return none("short_baseline");
  if ([...data.previous, ...data.current].some((r) => r.cell === null)) {
    b.exhaust(f.metric.id);
    return none("budget_exhausted");
  }
  const values = (rows: T_Buckets) => rows.map((r) => point(f.metric, r.cell ?? empty));
  const previous = values(data.previous),
    current = values(data.current);
  if (previous.filter((x) => x !== null).length < 14) return none("short_baseline");
  const p = f.metric.statistic === "proportion";
  const pairs = (rows: T_Buckets) => rows.map((r) => counts(r.cell ?? empty));
  const chart = p ? laney(pairs(data.previous), pairs(data.current)) : xmr(previous, current);
  if (chart === null) return none("degenerate_baseline");
  const points = data.current.map(({ at }, i) => {
    const value = current[i] ?? null,
      lcl = chart.limits[i]?.[0] ?? null,
      ucl = chart.limits[i]?.[1] ?? null;
    return {
      bucket_start_ms: at,
      value,
      lcl,
      ucl,
      signal: value !== null && lcl !== null && ucl !== null && (value < lcl || value > ucl),
    };
  });
  return {
    control: {
      method: p ? "laney_p" : "xmr",
      baseline: data.baseline,
      center: chart.center,
      points,
      observational: true,
    },
    control_unavailable: null,
  };
}
function series(f: T_SeriesQuery, b: Budget, now: number) {
  if (f.groups === undefined) return [];
  const groups = f.groups.map((g) => ({
    value: g.value === null ? null : String(g.value),
    events: sum(g.buckets.map((r) => r.cell?.events ?? 0)),
    cells: new Map<number, Cell | null>(g.buckets.map((r) => [r.at, r.cell])),
  }));
  if (!f.by && groups.length === 0) groups.push({ value: null, events: 0, cells: new Map() });
  groups.sort((a, b) => (b.events === a.events ? order(a.value, b.value) : b.events - a.events));
  if (groups.length > 8) {
    const other = new Map<number, Cell | null>();
    const overflow = groups.splice(8).flatMap((g) => [...g.cells]);
    for (const [at, rows] of Map.groupBy(overflow, ([time]) => time)) {
      const cells = rows.map(([, cell]) => cell).filter((c) => c !== null);
      other.set(at, cells.length !== rows.length ? null : merge(cells));
    }
    groups.push({ value: "other", events: 0, cells: other });
  }
  return groups.map(({ value, cells }) => {
    const points = [];
    for (let at: number = f.window.from_ms; at < f.window.to_ms; at += f.step) {
      const cell = cells.get(at);
      const s = estimate(f.metric, cell === undefined ? empty : cell, b).summary;
      points.push({
        bucket_start_ms: at,
        estimate: s.estimate,
        ci: s.ci,
        ci_unavailable: s.ci_unavailable,
        n_units: s.n_units,
        partial: at + f.step > Math.min(f.watermark, now),
      });
    }
    return { stratum: value, points };
  });
}
function distribution(cell: Cell, measure: string) {
  const hist = histogram(cell.units),
    total = sum(hist.map((r) => r.count));
  const buckets = hist.map(({ bits, count }) => ({
    lower: bits === 0 ? 0 : 2 ** (bits - 1),
    upper: 2 ** bits - 1,
    count,
  }));
  let running = 0;
  const ecdf = buckets.map(({ upper, count }) => {
    running += count;
    return { upper, p: running / total };
  });
  return { measure, resolution: "log2", buckets, ecdf };
}
function overview(f: T_Overview, b: Budget, now: number) {
  const entries = [];
  const exposure = f.emitted + f.dropped;
  for (const s of f.scores) {
    const compared = compare(s.metric, s.previous, s.current, s.seed, b, true);
    const { difference: delta, relative } = compared;

    const duration = f.previous.to_ms - f.previous.from_ms;
    const days = Math.max(1, Math.floor(duration / 86400000));
    let parts = 12;
    while (days % parts !== 0) parts--;
    const step = (days / parts) * 86400000;
    const indexed = new Map<number, Cell | null>(s.sparkline?.map(({ at, cell }) => [at, cell]));
    const sparkline =
      s.sparkline === undefined
        ? undefined
        : Array.from({ length: Math.ceil(duration / step) }, (_, i) => {
            const at = f.previous.to_ms + i * step;
            const cell = indexed.get(at);
            return {
              bucket_start_ms: at,
              estimate: cell === undefined || cell === null ? null : point(s.metric, cell),
              partial: at + step > Math.min(f.watermark, now),
            };
          });
    if (s.sparkline?.some((r) => r.cell === null) === true) b.exhaust(s.metric.id);
    entries.push({
      domain: s.domain,
      row: {
        ...compared.b,
        metric: s.metric.id,
        version: s.version,
        role: s.role,
        unit: s.unit,
        direction: s.direction,
        lifecycle: s.lifecycle,
        delta:
          delta.estimate === null
            ? null
            : { ...delta, previous: f.previous, relative, observational: true },
        delta_unavailable: delta.estimate === null ? delta.ci_unavailable : null,
        coverage: {
          projector_lag_ms:
            s.updated.length === 0 ? null : Math.max(0, now - Math.min(...s.updated)),
          capture_drop_rate: exposure === 0 ? null : f.dropped / exposure,
          capture_scope: "installation",
          excluded_facts: s.current.excluded,
        },
        ...(sparkline === undefined ? {} : { sparkline }),
      },
    });
  }
  const groups = Map.groupBy(entries, (e) => e.domain);
  return {
    schema: "matrix.evals.overview/v1",
    domains: [...groups]
      .sort(([a], [b]) => order(a, b))
      .map(([domain, metrics]) => ({ domain, metrics: metrics.map((m) => m.row) })),
    budget: b.body(),
  };
}
function render(f: T_Fact, b: Budget, now: number): unknown {
  switch (f.tag) {
    case "health":
      return health(f, now);
    case "overview":
      return overview(f, b, now);
    case "drilldown":
      return drill(f, b);
    case "compare":
      return {
        schema: "matrix.evals.compare/v1",
        ...compare(f.metric, f.a, f.b, f.seed, b),
        budget: b.body(),
      };
    case "metric": {
      const summary = estimate(f.metric, f.total.cell, b, f.total.excluded).summary;
      return {
        schema: "matrix.evals.metric/v1",
        summary,
        series: series(f, b, now),
        distribution:
          f.distribution !== undefined &&
          f.total.cell !== null &&
          summary.estimate !== null &&
          f.metric.statistic === "quantile"
            ? distribution(f.total.cell, f.distribution)
            : null,
        ...control(f, b),
        budget: b.body(),
      };
    }
  }
}
export function view(command: T_Command): T_Answer | Refusal {
  const [f] = command.facts;
  if (f === undefined)
    return decodeAnswer({
      tag: "overview",
      value: {
        schema: "matrix.evals.overview/v1",
        domains: [],
        budget: { points: 0, exhausted: [] },
      },
    });
  if (command.facts.length !== 1 || !valid(f)) return new Refusal();
  const b = budget(f.tag === "health" ? 0 : f.remaining);
  const value = render(f, b, command.nowMs);
  return b.valid() ? decodeAnswer({ tag: f.tag, value }) : new Refusal();
}
