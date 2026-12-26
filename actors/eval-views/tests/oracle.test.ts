import { test } from "bun:test";
import { assert } from "../../../tools/test-assert.ts";
import vectors from "../../../components/evals-stats/oracle/vectors.json";
import { bootstrap, ratio, quantile, difference, type Unit } from "../statistics";
import { laney, xmr } from "../charts";
import { betaPrior, normalPrior, design } from "../shrink";

import { check, list, number, object, text } from "./check";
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
function betaStrata(data: Readonly<Record<string, unknown>>) {
  return list(data["strata"]).map((row): readonly [number, number, number] => [
    ...pair(row),
    number(list(row)[2]),
  ]);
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
      return betaPrior(betaStrata(data), 1e-10);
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
for (const v of vectors.vectors) {
  test(v.id, () => check(evaluate(v.estimator, v.input), v.expected, v.id));
  if (v.estimator === "eb_beta_binomial") {
    test(v.id + " at the Rust stopping tolerance", () => {
      const fit = betaPrior(betaStrata(object(v.input)));
      const expected = object(v.expected);
      check(fit.shrunk, expected["shrunk"], v.id + ".shrunk");
      check(fit.reason, expected["reason"], v.id + ".reason");
      if (fit.prior === null) check(null, expected["prior"], v.id + ".prior");
      else {
        const prior = object(expected["prior"]);
        const tolerance = number(object(v.tolerances)["prior"]);
        for (const key of ["alpha", "beta"] as const)
          assert(Math.abs(fit.prior[key] - number(prior[key])) <= tolerance);
      }
    });
  }
}

test("large counts converge at the Rust beta-binomial stopping tolerance", () => {
  const fit = betaPrior([
    [2904, 6580, 2.9095857720822096],
    [4108, 8820, 3.7126990447286516],
    [246, 549, 2.987599585670978],
    [1508, 3484, 1.9432493995409459],
    [2356, 5266, 1.158804565668106],
    [1196, 2783, 2.3656139180529863],
    [398, 990, 2.8918090106453747],
    [2662, 5987, 2.7905029302928597],
  ]);
  check(fit.prior, { alpha: 376942.2504579266, beta: 470486.2416983464 }, "prior");
  check(fit.shrunk?.[0], 0.44479791274329233, "shrunk[0]");
});
