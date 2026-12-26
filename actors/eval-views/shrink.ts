import { sum } from "./statistics";
type Fit<P> = {
  readonly prior: P | null;
  readonly shrunk: readonly (number | null)[] | null;
  readonly reason: string | null;
};
type Beta = { readonly alpha: number; readonly beta: number };
type Normal = { readonly mean: number; readonly tau_squared: number };
const unsupported: Fit<never> = { prior: null, shrunk: null, reason: "eb_unsupported" };
export function design(events: number, trials: number, variance: number | null): number {
  if (events <= 0 || events >= trials || variance === null) return 1;
  const p = events / trials;
  return Math.max(1, variance / ((p * (1 - p)) / trials));
}
export function normalPrior(strata: readonly (readonly [number, number | null])[]): Fit<Normal> {
  const all = strata.map(([x, se]) =>
    se === null || se < 0 || !Number.isFinite(se * se) || !Number.isFinite(x)
      ? null
      : { x, v: se * se },
  );
  const valid = all.filter((row) => row !== null);
  if (valid.length < 3) return unsupported;
  const exact = valid.filter((row) => row.v === 0).map((row) => row.x);
  const avg = sum(exact) / exact.length;
  let tau: number;
  if (exact.length >= 2) tau = sum(exact.map((x) => (x - avg) ** 2)) / (exact.length - 1);
  else {
    const noisy = valid.filter((row) => row.v > 0);
    const scale = Math.min(...noisy.map((row) => row.v));
    const weighted = noisy.map(({ x, v }) => ({ x, w: scale / v }));
    let seen = 0,
      pairs = 0;
    for (const { w } of weighted) {
      pairs += seen * w;
      seen += w;
    }
    const center = exact[0] ?? sum(weighted.map(({ x, w }) => x * w)) / seen;
    const c = exact.length === 1 ? 2 * seen : (2 * pairs) / seen;
    tau = Math.max(
      0,
      (sum(weighted.map(({ x, w }) => (x - center) ** 2 * w)) - scale * (valid.length - 1)) / c,
    );
  }
  const scale = tau + Math.min(...valid.map((row) => row.v));
  const weight = (v: number) => scale / (tau + v);
  const mean =
    scale === 0
      ? avg
      : sum(valid.map(({ x, v }) => x * weight(v))) / sum(valid.map(({ v }) => weight(v)));
  if (!Number.isFinite(mean) || !Number.isFinite(tau)) return unsupported;
  return {
    prior: { mean, tau_squared: tau },
    shrunk: all.map((row) =>
      row === null ? null : row.v === 0 ? row.x : mean + (tau / (row.v + tau)) * (row.x - mean),
    ),
    reason: null,
  };
}

type Counts = { readonly y: number; readonly f: number };
type Triple = readonly [number, number, number];
function correction(inv: number): Triple {
  const s = inv * inv;
  return [
    inv * (1 / 12 - s * (1 / 360 - s * (1 / 1260 - s / 1680))),
    -0.5 * inv - s * (1 / 12 - s * (1 / 120 - s * (1 / 252 - s / 240))),
    s * (0.5 + inv * (1 / 6 - s * (1 / 30 - s * (1 / 42 - s / 30)))),
  ];
}
// Difference of log gamma and its first two derivatives, shifted to x >= 10.
function increment(start: number, n: number): Triple {
  let x = start,
    l = 0,
    g = 0,
    h = 0;
  while (x < 10) {
    const y = x + n,
      inv = n / y / x;
    l -= Math.log1p(n / x);
    g += inv;
    h -= inv * (1 / x + 1 / y);
    x++;
  }
  const y = x + n,
    r = Math.log1p(n / x),
    a = correction(1 / x),
    b = correction(1 / y);
  return [
    (y - 0.5) * r + n * (Math.log(x) - 1) + (b[0] - a[0]) + l,
    r + (b[1] - a[1]) + g,
    -(n / y) / x + (b[2] - a[2]) + h,
  ];
}
function likelihood(rows: readonly Counts[], odds: number, logK: number) {
  const p = 1 / (1 + Math.exp(-odds)),
    k = Math.exp(logK),
    alpha = p * k,
    beta = (1 - p) * k;
  let value = 0,
    ga = 0,
    gb = 0,
    ha = 0,
    hb = 0,
    ht = 0;
  for (const { y, f } of rows) {
    const a = increment(alpha, y),
      b = increment(beta, f),
      t = increment(k, y + f);
    value += a[0] + b[0] - t[0];
    ga += a[1] - t[1];
    gb += b[1] - t[1];
    ha += a[2];
    hb += b[2];
    ht += t[2];
  }
  const dp = k * p * (1 - p),
    gm = dp * (ga - gb),
    gc = alpha * ga + beta * gb;
  const m = dp ** 2 * (ha + hb) + (1 - 2 * p) * gm,
    cross = dp * (alpha * ha - beta * hb) + gm,
    c = alpha ** 2 * ha + beta ** 2 * hb - k ** 2 * ht + gc;
  return { value, gm, gc, m, cross, c, prior: { alpha, beta } };
}
function fit(rows: readonly Counts[], tolerance: number): Beta | null {
  const events = sum(rows.map((r) => r.y)),
    failures = sum(rows.map((r) => r.f)),
    p = events / (events + failures);
  if (!(p > 0 && p < 1)) return null;
  const limit = events * Math.log(p) + failures * Math.log1p(-p);
  const roundoff = 32 * Number.EPSILON * (1 + Math.abs(limit));
  const rates = rows.map((r) => r.y / (r.y + r.f)),
    avg = sum(rates) / rows.length;
  const spread = sum(rates.map((r) => (r - avg) ** 2)) / (rows.length - 1);
  const inv = sum(rows.map((r) => 1 / (r.y + r.f))) / rows.length;
  const rho = Math.min(
    0.95,
    Math.max(0.05, (spread / (p * (1 - p)) - inv) / Math.max(0.05, 1 - inv)),
  );
  let odds = Math.log(p / (1 - p)),
    logK = Math.log(1 / rho - 1);
  let state = likelihood(rows, odds, logK);
  for (let i = 0; i < 100; i++) {
    const { m, c, cross, gm, gc } = state,
      det = m * c - cross ** 2,
      gradient = Math.hypot(gm, gc);
    const newton = m < 0 && det > 0;
    let a = newton ? (cross * gc - c * gm) / det : gm / Math.max(-m, 1);
    let b = newton ? (cross * gm - m * gc) / det : gc / Math.max(-c, 1);
    if (newton && gradient < tolerance && Math.hypot(a, b) < tolerance)
      return state.value > limit + roundoff ? state.prior : null;
    const scale = Math.max(Math.abs(a), Math.abs(b), 2) / 2;
    a /= scale;
    b /= scale;
    let moved = false;
    for (let j = 0; j < 30; j++) {
      const s = 0.5 ** j,
        u = odds + s * a,
        v = logK + s * b;
      if (Math.abs(u) >= 25 || v < -14 || v >= 18.42) continue;
      const next = likelihood(rows, u, v);
      if (
        next.value >= state.value + 1e-4 * s * (gm * a + gc * b) ||
        (newton &&
          Math.abs(next.value - state.value) <= roundoff &&
          Math.hypot(next.gm, next.gc) < gradient)
      ) {
        state = next;
        odds = u;
        logK = v;
        moved = true;
        break;
      }
    }
    if (!moved) return null;
  }
  return null;
}
// Rust stops at 1e-7. The independent SciPy oracle also checks the
// internal prior with a tighter solve than the displayed posterior needs.
export function betaPrior(strata: readonly Triple[], tolerance: 1e-7 | 1e-10 = 1e-7): Fit<Beta> {
  const counts = strata.map(([events, trials, effect]) => {
    if (trials <= 0 || events < 0 || events > trials) return null;
    const d = events === 0 || events === trials ? 1 : Math.max(1, effect);
    return Number.isFinite(d) ? { y: events / d, f: (trials - events) / d } : null;
  });
  const valid = counts.filter((row) => row !== null);
  const prior = valid.length < 3 ? null : fit(valid, tolerance);
  if (prior === null) return unsupported;
  return {
    prior,
    shrunk: counts.map((r) =>
      r === null ? null : (r.y + prior.alpha) / (r.y + r.f + prior.alpha + prior.beta),
    ),
    reason: null,
  };
}
