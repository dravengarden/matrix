import { sum } from "./statistics";
type Pair = readonly [number, number];
type Chart = { readonly center: number; readonly limits: readonly (Pair | null)[] };
function range(values: readonly number[]): number {
  return values.length < 2
    ? 0
    : sum(values.slice(1).map((x, i) => Math.abs(x - (values[i] ?? x)))) / (values.length - 1);
}
export function laney(baseline: readonly Pair[], points: readonly Pair[]): Chart | null {
  const valid = ([y, n]: Pair) => n > 0 && y >= 0 && y <= n;
  const days = baseline.filter(valid);
  const center = sum(days.map(([y]) => y)) / sum(days.map(([, n]) => n));
  if (!(center > 0 && center < 1)) return null;
  const se = (n: number) => Math.sqrt((center * (1 - center)) / n);
  const sigma = range(days.map(([y, n]) => (y / n - center) / se(n))) / 1.128;
  if (sigma === 0 || !Number.isFinite(sigma)) return null;
  return {
    center,
    limits: points.map((row) => {
      const margin = 3 * sigma * se(row[1]);
      return valid(row) ? [Math.max(0, center - margin), Math.min(1, center + margin)] : null;
    }),
  };
}
export function xmr(
  baseline: readonly (number | null)[],
  points: readonly (number | null)[],
): Chart | null {
  const days = baseline.filter((x) => x !== null && Number.isFinite(x)).filter((x) => x !== null);
  const margin = 2.66 * range(days);
  if (margin === 0 || !Number.isFinite(margin)) return null;
  const center = sum(days) / days.length;
  return {
    center,
    limits: points.map((x) => (x === null ? null : [center - margin, center + margin])),
  };
}
