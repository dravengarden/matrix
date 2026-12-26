export type Estimate = {
  readonly estimate: number | null;
  readonly ci: readonly number[] | null;
  readonly reason: string | null;
};
export type Difference = { readonly absolute: Estimate; readonly relative: Estimate };
export type Ratio = {
  readonly summary: Estimate;
  readonly standard_error: number | null;
  readonly influences: ReadonlyMap<number, number>;
};
export type Unit = {
  readonly key: number;
  readonly numerator: number;
  readonly denominator: number;
  readonly bins?: readonly Bin[];
};
export type Bin = { readonly bits: number; readonly count: number };

export function sum(items: readonly number[]): number {
  return items.reduce((a, b) => a + b, 0);
}
export function unavailable(reason: string): Estimate {
  return { estimate: null, ci: null, reason };
}
function interval(estimate: number, ci: readonly number[] | null): Estimate {
  return { estimate, ci, reason: ci === null ? "insufficient_units" : null };
}
function se(values: readonly number[]): number | null {
  const n = values.length;
  return n < 2 ? null : Math.sqrt(sum(values.map((x) => x * x)) * (n / (n - 1)));
}
function normal(x: number, error: number | null): readonly number[] | null {
  if (error === null) return null;
  const margin = 1.959963984540054 * error;
  return [x - margin, x + margin];
}
function logistic(x: number): number {
  return x >= 0 ? 1 / (1 + Math.exp(-x)) : Math.exp(x) / (1 + Math.exp(x));
}
export function ratio(units: readonly Unit[], kind: string): Ratio {
  const groups = new Map<number, { readonly x: number; readonly y: number }>();
  for (const unit of units) {
    const old = groups.get(unit.key);
    groups.set(unit.key, {
      x: (old?.x ?? 0) + unit.numerator,
      y: kind === "mean_per_unit" ? 1 : (old?.y ?? 0) + unit.denominator,
    });
  }
  const ordered = [...groups].sort(([a], [b]) => a - b);
  const n = sum(ordered.map(([, v]) => v.x)),
    d = sum(ordered.map(([, v]) => v.y));
  const p = n / d;
  if (
    d === 0 ||
    !Number.isFinite(p) ||
    !Number.isFinite(d) ||
    (kind === "proportion" && (p < 0 || p > 1))
  ) {
    return {
      summary: unavailable(d === 0 ? "no_exposure" : "invalid_input"),
      standard_error: null,
      influences: new Map(),
    };
  }
  const influences = new Map<number, number>();
  for (const [key, { x, y }] of ordered) influences.set(key, (x - p * y) / d);
  const error = se([...influences.values()]);
  let summary = interval(p, normal(p, error));
  if (kind === "proportion") {
    if (p === 0 || p === 1) summary = { estimate: p, ci: null, reason: "boundary" };
    else if (error !== null)
      summary = interval(
        p,
        normal(Math.log(p) - Math.log1p(-p), error / (p * (1 - p)))?.map(logistic) ?? null,
      );
  }
  return { summary, standard_error: error, influences };
}
export function difference(a: Ratio, b: Ratio): Difference {
  const x = a.summary.estimate,
    y = b.summary.estimate;
  if (x === null || y === null) {
    const missing = unavailable((x === null ? a : b).summary.reason ?? "no_exposure");
    return { absolute: missing, relative: missing };
  }
  const keys = [...new Set([...a.influences.keys(), ...b.influences.keys()])].sort((l, r) => l - r);
  const error = (left: number, right: number) =>
    se(keys.map((k) => (b.influences.get(k) ?? 0) / right - (a.influences.get(k) ?? 0) / left));
  return {
    absolute: interval(y - x, normal(y - x, error(1, 1))),
    relative:
      x <= 0 || y <= 0
        ? unavailable("nonpositive_baseline")
        : interval(
            y / x - 1,
            normal(Math.log(y) - Math.log(x), error(x, y))?.map(Math.expm1) ?? null,
          ),
  };
}
export function histogram(units: readonly Unit[]): readonly Bin[] {
  const counts = new Map<number, number>();
  for (const unit of units)
    for (const { bits, count } of unit.bins ?? [])
      if (count > 0) counts.set(bits, (counts.get(bits) ?? 0) + count);
  return [...counts].sort(([a], [b]) => a - b).map(([bits, count]) => ({ bits, count }));
}
export function quantile(bins: readonly Bin[], q: number): number | null {
  const rank = q * sum(bins.map((b) => b.count));
  let before = 0;
  for (const { bits, count } of bins) {
    if (count <= 0) continue;
    if (rank <= before + count) {
      if (bits === 0) return 0;
      const lo = 2 ** (bits - 1),
        hi = 2 ** bits - 1;
      return Math.max(lo, Math.min(hi, lo * 2 ** (((rank - before) / count) * Math.log2(hi / lo))));
    }
    before += count;
  }
  return null;
}
function percentiles(input: readonly number[]): readonly number[] | null {
  const draws = input.toSorted((a, b) => a - b);
  const lo = draws[Math.ceil(draws.length / 40) - 1],
    hi = draws[Math.ceil((39 * draws.length) / 40) - 1];
  return lo === undefined || hi === undefined ? null : [lo, hi];
}
// SplitMix64 seeded with the low little-endian word of the host's SHA-256 digest.
function sampler(seed: bigint, n: number): () => number {
  let state = seed;
  return () => {
    state = BigInt.asUintN(64, state + 0x9e3779b97f4a7c15n);
    let z = BigInt.asUintN(64, (state ^ (state >> 30n)) * 0xbf58476d1ce4e5b9n);
    z = BigInt.asUintN(64, (z ^ (z >> 27n)) * 0x94d049bb133111ebn);
    return Number((z ^ (z >> 31n)) % BigInt(n));
  };
}
function byKey(units: readonly Unit[]): ReadonlyMap<number, readonly Bin[]> {
  const map = new Map<number, readonly Bin[]>();
  for (const [key, group] of Map.groupBy(units, (u) => u.key)) {
    const bins = histogram(group);
    if (bins.length > 0) map.set(key, bins);
  }
  return map;
}
// A paired draw uses one index sequence, including keys present on just one side.
export function bootstrap(
  a: readonly Unit[],
  b: readonly Unit[] | null,
  q: number,
  seed: bigint,
): Difference {
  const left = byKey(a),
    right = byKey(b ?? []);
  const keys = [...new Set([...left.keys(), ...right.keys()])].sort((x, y) => x - y);
  const x = quantile(histogram(a), q),
    y = b === null ? 1 : quantile(histogram(b), q);
  if (x === null || y === null)
    return { absolute: unavailable("no_exposure"), relative: unavailable("no_exposure") };
  const next = sampler(seed, keys.length);
  const absolute = new Array<number>(),
    relative = new Array<number>();
  const rows = keys.map((key) => ({ a: left.get(key) ?? [], b: right.get(key) ?? [] }));
  if (keys.length >= 2)
    for (let round = 0; round < 1000; round++) {
      const one = new Float64Array(65),
        two = new Float64Array(65);
      for (let i = 0; i < keys.length; i++) {
        const row = rows[next()];
        if (row === undefined) continue;
        for (const bin of row.a) one[bin.bits] = (one[bin.bits] ?? 0) + bin.count;
        for (const bin of row.b) two[bin.bits] = (two[bin.bits] ?? 0) + bin.count;
      }
      const read = (counts: Float64Array) =>
        quantile(
          Array.from(counts, (count, bits) => ({ count, bits })),
          q,
        );
      const l = read(one),
        r = b === null ? 1 : read(two);
      if (l === null || r === null) continue;
      absolute.push(b === null ? l : r - l);
      if (l > 0 && r > 0) relative.push(r / l - 1);
    }
  return {
    absolute: interval(b === null ? x : y - x, percentiles(absolute)),
    relative:
      x <= 0 || y <= 0
        ? unavailable("nonpositive_baseline")
        : interval(y / x - 1, percentiles(relative)),
  };
}
