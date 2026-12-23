import { afterEach, test } from "bun:test";
import { assertEquals, assertRejects } from "../../../../tools/test-assert.ts";
import { evalsFixtureAnswer } from "../fixtures/evalsFixture";
import {
  EvalsReadError,
  evalsReads,
  evalsSearchParams,
  mcpReadSnippet,
  metricQuery,
} from "./evalsApi";

const original = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = original;
});

function serve(answer: (url: URL) => Response, seen: URL[] = []) {
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    assertEquals(init?.method, "GET");
    const url = new URL(String(input), "http://matrix.test");
    seen.push(url);
    return answer(url);
  }) as typeof fetch;
  return seen;
}

test("reads send stable GET queries with CSV filters and parse §5 shapes", async () => {
  const seen = serve((url) => {
    const fixture = evalsFixtureAnswer(url.pathname, url.searchParams)!;
    return Response.json(fixture.body, { status: fixture.status });
  });
  const overview = await evalsReads.overview({
    window: "7d",
    filters: { provider: ["codex", "claude-code"] },
  });
  assertEquals(overview.domains.length, 3);
  assertEquals(seen[0]!.pathname, "/api/evals/overview");
  assertEquals(
    seen[0]!.search,
    "?window=7d&provider=codex%2Cclaude-code&include=sparkline&detail=full",
  );
  const metric = await evalsReads.metric({
    metric: "evals-tools/tool_latency_p95",
    window: "28d",
    granularity: "auto",
    by: null,
  });
  assertEquals(metric.distribution?.buckets.length, 12);
  assertEquals(seen[1]!.searchParams.get("include"), "series,distribution,control");
  assertEquals(seen[1]!.searchParams.has("by"), false);
  const health = await evalsReads.health();
  assertEquals(health.vela.unsent_facts, 12);
  assertEquals(seen[2]!.search, "");
  // Exemplars stay inside 90 days.
  await evalsReads.exemplars({ metric: "m/x", window: "90d" });
  await evalsReads.drilldown({ metric: "m/x", window: "28d", dim: "provider" });
});

test("409 evals_off and 429 Retry-After are typed errors", async () => {
  serve(() => Response.json({ error: "evals_off" }, { status: 409 }));
  const off = await assertRejects(() => evalsReads.overview({ window: "7d" }), EvalsReadError);
  assertEquals([off.status, off.code], [409, "evals_off"]);
  serve(() => Response.json({ error: "busy" }, { status: 429, headers: { "Retry-After": "2" } }));
  const busy = await assertRejects(() => evalsReads.health(), EvalsReadError);
  assertEquals([busy.status, busy.retryAfterMs], [429, 2_000]);
});

test("a response with another schema is refused", async () => {
  serve(() =>
    Response.json({ schema: "matrix.evals.overview/v2", domains: [], release_markers: [] }),
  );
  await assertRejects(
    () => evalsReads.overview({ window: "7d" }),
    Error,
    "Unsupported Evals response schema",
  );
});

test("MCP snippets flatten filters and ask for compact output", () => {
  const query = metricQuery({
    metric: "evals-cache/cache_hit_ratio",
    window: "28d",
    granularity: "day",
    by: "model",
    filters: { model: ["sol-6.2"] },
  });
  assertEquals(
    mcpReadSnippet("metric", query),
    `matrix.control.read('evals.metric', {"query":{"metric":"evals-cache/cache_hit_ratio","window":"28d","granularity":"day","by":"model","include":"series,distribution,control","model":"sol-6.2","detail":"compact"}})`,
  );
  assertEquals(evalsSearchParams({ a: "", b: null, c: ["x", "y"] }).toString(), "c=x%2Cy");
});
