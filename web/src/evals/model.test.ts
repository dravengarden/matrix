import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { EvalsReadError } from "./api/evalsApi";
import { overviewFixture, healthFixture } from "./fixtures/evalsFixture";
import {
  classifyReadFailure,
  deltaText,
  EVALS_MAX_RETRIES,
  formatDifference,
  formatValue,
  healthTables,
  intervalLabel,
  omittedLabel,
  scorecardCsv,
} from "./model";
import { readStateForFailure } from "./useEvalsWorkspace";

test("409 evals_off hides the workspace; other 409s are errors", () => {
  const off = new EvalsReadError(409, "evals_off", null, "off");
  assertEquals(classifyReadFailure(off, 0), { kind: "off" });
  assertEquals(readStateForFailure(classifyReadFailure(off, 0)), { status: "off" });
  assertEquals(
    classifyReadFailure(new EvalsReadError(409, "conflict", null, "x"), 0).kind,
    "error",
  );
});

test("429 retries after Retry-After, bounded, then reports busy", () => {
  const busy = new EvalsReadError(429, "busy", 2_000, "busy");
  assertEquals(classifyReadFailure(busy, 0), { kind: "retry", delayMs: 2_000, attempt: 1 });
  assertEquals(readStateForFailure(classifyReadFailure(busy, 0)), {
    status: "retrying",
    attempt: 1,
    delayMs: 2_000,
  });
  // Missing or absurd Retry-After stays inside [0.5 s, 10 s].
  assertEquals(classifyReadFailure(new EvalsReadError(429, null, null, "busy"), 1), {
    kind: "retry",
    delayMs: 2_000,
    attempt: 2,
  });
  assertEquals(classifyReadFailure(new EvalsReadError(429, null, 600_000, "busy"), 1), {
    kind: "retry",
    delayMs: 10_000,
    attempt: 2,
  });
  assertEquals(classifyReadFailure(busy, EVALS_MAX_RETRIES).kind, "error");
});

test("403 is operator-only and unknown errors keep their message", () => {
  assertEquals(classifyReadFailure(new EvalsReadError(403, null, null, "operators only"), 0), {
    kind: "forbidden",
    message: "operators only",
  });
  assertEquals(classifyReadFailure(new Error("boom"), 0), { kind: "error", message: "boom" });
});

test("values, intervals and differences are formatted by unit without verdicts", () => {
  assertEquals(formatValue(0.912, "ratio"), "91.2%");
  assertEquals(formatValue(0.0042, "ratio"), "0.42%");
  assertEquals(formatValue(4200, "ms"), "4.2 s");
  assertEquals(formatValue(340, "ms"), "340 ms");
  assertEquals(formatValue(1_572_864, "bytes"), "1.5 MiB");
  assertEquals(formatValue(null, "ratio"), "—");
  assertEquals(intervalLabel([0.9, 0.92], null, "ratio"), "[90%, 92%]");
  assertEquals(intervalLabel(null, "budget_exhausted", "ratio"), "No CI: read budget exhausted");
  assertEquals(formatDifference(0.012, "ratio"), "+1.2 pp");
  assertEquals(formatDifference(-0.012, "ratio"), "−1.2 pp");
  const missing = deltaText(null, "budget_exhausted", "ratio");
  assertEquals(missing.absolute, "—");
  assertEquals(missing.note, "No comparison: read budget exhausted");
});

test("omitted counts and CSV projections keep raw values", () => {
  assertEquals(omittedLabel({}), null);
  assertEquals(
    omittedLabel({ metrics: 1, release_markers: 0 }),
    "Omitted from this response: 1 metrics.",
  );
  const csv = scorecardCsv(overviewFixture());
  assertEquals(csv.header.length, csv.rows[0]!.length);
  const spent = csv.rows.find((row) => row[1] === "evals-cache/cache_write_per_turn")!;
  assertEquals([spent[8], spent[9], spent[11]], [null, null, "budget_exhausted"]);
  const tables = healthTables(healthFixture());
  assertEquals(tables.facts.rows[0], ["turn", 8210, 2]);
});
