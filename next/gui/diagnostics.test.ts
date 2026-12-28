import { decodeSummary, Refusal } from "../crates/service/contract.generated.ts";
import { expect, test } from "bun:test";
import { diagnostics } from "./diagnostics.ts";
import type { Located } from "./maintenance.ts";

const rows: Located[] = ["n-a", "n-b"].map(session => {
  const summary = decodeSummary({
    session, title: "private title", created_ms: 100, changed_ms: 200, last: 0, activity: "idle",
    approvals: 0, questions: 0, queued: 0, provider: "test", start: { tag: "held", reason: "private reason" },
  });
  if (summary instanceof Refusal) throw new Error("Bad fixture");
  return { summary, machine: "test" };
});
test("logs page by stable identity and omit free text even in detail and incidents", async () => {
  const get = (path: string) => diagnostics(new URL("https://example.test/api/" + path), rows, 300);
  expect(await get("logs?limit=1").json()).toMatchObject({ next_cursor: "n-b.200.start_held" });
  expect(await get("logs?cursor=n-b.200.start_held").json()).toMatchObject({ items: [{ session_ref: "n-b" }] });
  expect(await get("logs?severity=warning").json()).toEqual({ items: [] });
  expect(await get("logs?from_ms=250").json()).toEqual({ items: [] });
  for (const path of ["logs", "logs/n-a.200.start_held", "observability/overview?window=1h"]) {
    const reply = get(path);
    expect(reply.ok).toBe(true);
    expect(await reply.text()).not.toContain("private");
  }
});

import { evaluateSessions } from "./evals.ts";
test("Evals uses real cohorts and withholds unsupported or empty estimates", async () => {
  const get = (path: string) => evaluateSessions(new URL("https://example.test/api/evals/" + path), rows, 300);
  expect(await get("metric?window=1d").json()).toMatchObject({ summary: { estimate: 1, n_units: 2 } });
  expect(await get("metric?provider=other").json()).toMatchObject({ summary: { estimate: null, n_units: 0 } });
  expect(await get("compare?a_window=1d&b_window=7d").json()).toMatchObject({ shared_units: 2 });
  expect(get("metric?metric=missing").ok).toBe(false);
  for (const name of ["registry","overview","health","drilldown","exemplars"]) {
    const response = get(name);
    expect(response.ok).toBe(true);
    expect(await response.text()).not.toContain("private");
  }
});
