import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import vectors from "../../../components/evals-stats/oracle/vectors.json";
import { bootstrap, ratio, quantile, difference, type Unit } from "../statistics";
import { laney, xmr } from "../charts";
import { betaPrior, normalPrior, design } from "../shrink";

function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return raw !== null && typeof raw === "object" && !Array.isArray(raw);
}
function object(raw: unknown) {
  assert(record(raw));
  return raw;
}
function list(raw: unknown): readonly unknown[] {
  assert(Array.isArray(raw));
  return raw;
}
function text(raw: unknown) {
  assert(typeof raw === "string");
  return raw;
}
function number(raw: unknown) {
  assert(typeof raw === "number");
  return raw;
}
function nullable(raw: unknown) {
  return raw === null ? null : number(raw);
}
function pair(raw: unknown): readonly [number, number] {
  const [a, b] = list(raw);
  return [number(a), number(b)];
}
function bins(raw: unknown) {
  return Object.entries(object(raw)).map(([k, v]) => ({ bits: Number(k), count: number(v) }));
}
// Compare every field with one fixed absolute + relative tolerance across engines.
function check(actual: unknown, expected: unknown, path: string) {
  if (typeof expected === "number") {
    const x = number(actual);
    assert(
      Math.abs(x - expected) <= 1e-9 * Math.max(1, Math.abs(expected)),
      path + " " + x + " vs " + expected,
    );
  } else if (Array.isArray(expected)) {
    const values = list(actual);
    assertEquals(values.length, expected.length, path);
    list(expected).forEach((v, i) => check(values[i], v, path + "[" + i + "]"));
  } else if (record(expected)) {
    const values = object(actual);
    assertEquals(Object.keys(values).sort(), Object.keys(expected).sort(), path);
    for (const [k, v] of Object.entries(expected)) check(values[k], v, path + "." + k);
  } else assertEquals(actual, expected, path);
}
function evaluate(kind: string, input: unknown): unknown {
  const data = object(input);
  const keys = new Map<string, { session_id: string; session_created_at_ms: number }>();
  function key(raw: unknown) {
    const k = object(object(raw)["key"]),
      session_id = k["session_id"];
    assert(typeof session_id === "string");
    const session_created_at_ms = number(k["session_created_at_ms"]);
    const id = JSON.stringify([session_id, session_created_at_ms]);
    keys.set(id, { session_id, session_created_at_ms });
    return id;
  }
  for (const field of ["clusters", "a", "b"]) for (const row of list(data[field] ?? [])) key(row);
  const names = [...keys.keys()].sort((x, y) => {
    const a = keys.get(x),
      b = keys.get(y);
    assert(a !== undefined && b !== undefined);
    return a.session_id === b.session_id
      ? a.session_created_at_ms - b.session_created_at_ms
      : a.session_id < b.session_id
        ? -1
        : 1;
  });
  function units(field: string): readonly Unit[] {
    return list(data[field]).map((item) => {
      const r = object(item);
      return {
        key: names.indexOf(key(item)),
        numerator: number(r["numerator"] ?? 0),
        denominator: number(r["denominator"] ?? 0),
        bins: bins(r["histogram"] ?? {}),
      };
    });
  }
  switch (kind) {
    case "ratio_estimate":
    case "proportion_estimate":
    case "mean_per_unit": {
      const r = ratio(units("clusters"), kind.replace("_estimate", ""));
      return {
        ...r,
        influences: [...r.influences].map(([i, value]) => ({
          key: keys.get(names[i] ?? ""),
          value,
        })),
      };
    }
    case "difference": {
      const side = (s: string) =>
        ratio(units(s), text(data[s + "_kind"] ?? "ratio").replace(/^mean$/, "mean_per_unit"));
      return difference(side("a"), side("b"));
    }
    case "histogram_quantile": {
      const estimate = quantile(bins(data["histogram"]), number(data["q"]));
      return { estimate, reason: estimate === null ? "no_exposure" : null, resolution: "log2" };
    }
    case "quantile_estimate":
    case "quantile_difference": {
      // First eight SHA-256 bytes of the Rust oracle seeds, read little endian.
      assert(data["seed"] === "evals-π" || data["seed"] === "paired windows");
      const seed = data["seed"] === "evals-π" ? 16575580502778055620n : 1991963760267054354n;
      const q = number(data["q"]);
      if (kind === "quantile_difference") return bootstrap(units("a"), units("b"), q, seed);
      return { ...bootstrap(units("clusters"), null, q, seed).absolute, resolution: "log2" };
    }
    case "binomial_design_effect":
      return {
        deff: design(
          number(data["events"]),
          number(data["trials"]),
          number(data["clustered_variance"]),
        ),
      };
    case "eb_normal":
      return normalPrior(
        list(data["strata"]).map((row) => [number(list(row)[0]), nullable(list(row)[1])]),
      );
    case "eb_beta_binomial":
      return betaPrior(list(data["strata"]).map((row) => [...pair(row), number(list(row)[2])]));
    case "laney_p_chart":
    case "xmr_chart": {
      const a = list(data["baseline"]),
        b = list(data["points"]);
      const control =
        kind === "laney_p_chart"
          ? laney(a.map(pair), b.map(pair))
          : xmr(a.map(nullable), b.map(nullable));
      return { control, reason: control === null ? "degenerate_baseline" : null };
    }
    default:
      throw new Error(kind);
  }
}
for (const v of vectors.vectors)
  test(v.id, () => check(evaluate(v.estimator, v.input), v.expected, v.id));
