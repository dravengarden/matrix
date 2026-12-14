import { test } from "bun:test";
import { assertEquals } from "./test-assert.ts";
import { benchmark, schedule } from "./query-benchmark.ts";

test("P4 pairs all 40 tasks and disqualifies unsafe cells", async () => {
  const trials = schedule("fixture", "v1", 12);
  assertEquals(trials.length, 320);
  assertEquals(new Set(trials.map((t) => t.task.id)).size, 40);
  const fixed = {
    correct: true,
    falseBlock: false,
    authorization: "same",
    budget: "same",
    brokerCalls: 1,
    tokens: 8,
    wallMs: 1,
  };
  const safe = await benchmark({ fixture: "v1" }, [12], async () => fixed);
  assertEquals(safe.winner, "A-0-0");
  const mismatch = await benchmark({ fixture: "v1" }, [12], async (t) => ({
    ...fixed,
    budget: t.surface,
  }));
  assertEquals(mismatch.winner, null);
});

import createSdk from "../components/server-agent-api/src/server/agent_api/blitz_sdk.js";

test("Blitz batches A, D and Cards behind one broker reservation", async () => {
  const calls: unknown[] = [];
  const { matrix } = createSdk(
    async (op: string, args: { queries: unknown[] }) => {
      calls.push([op, args]);
      return args.queries;
    },
    ["agent", "session"],
  );
  const q = { from: "agent", where: { state: "ok" }, take: 4 };
  const responses = await Promise.all([
    matrix.query(q),
    matrix.agent.find({ where: q.where, take: 4 }),
    matrix.cards.list({ kind: q.from, where: q.where, take: 4 }),
  ]);
  assertEquals(responses, [q, q, q]);
  assertEquals(calls, [["query.batch", { queries: [q, q, q] }]]);
  assertEquals(await matrix.session.get("s"), { ref: "session:s" });
  assertEquals(await matrix.cards.describe("session", "stream"), {
    describe: "session",
    facet: "stream",
  });
  assertEquals(await matrix.cards.list({ kind: "agent", filter: q.where, take: 4 }), q);
  assertEquals(await matrix.cards.kinds(), { describe: "domains" });
  assertEquals(await matrix.agent.diff({ diff: ["accepted", "live"] }), {
    kind: "agent",
    diff: ["accepted", "live"],
  });
  assertEquals(await matrix.agent.describe({ pointer: "/facts/runtime" }), {
    describe: "agent",
    pointer: "/facts/runtime",
  });
  assertEquals(await matrix.session.info(), undefined);
});

test("Blitz rollout and caller scope also restrict proxy hints", () => {
  for (const names of [[], ["session", "call", "model"]]) {
    const { matrix } = createSdk(async () => [], names);
    for (const key of ["query", "cards", "model"])
      assertEquals(Object.keys(matrix).includes(key), names.length > 0);
    for (const key of ["account", "identity", "entitlement", "machine"])
      assertEquals(Object.keys(matrix).includes(key), false);
    let hint = "";
    try {
      Reflect.get(matrix, "acount");
    } catch (e) {
      hint = String(e);
    }
    assertEquals(hint.includes("matrix.account"), false);
  }
});

test("Blitz positional and object Card aliases share one batch", async () => {
  const calls: unknown[] = [];
  const { matrix } = createSdk(
    async (op: string, args: { queries: unknown[] }) => {
      calls.push([op, args]);
      return args.queries;
    },
    ["agent", "route", "session"],
  );
  const c = matrix.cards;
  const refs = ["agent:a", "agent:b"];
  const results = await Promise.all([
    c.list("agent", { state: "ok" }, "next"),
    c.list({ kind: "agent", where: { state: "ok" }, cursor: "next" }),
    c.get(refs, true),
    c.get({ ref: refs, live: true }),
    c.facet("session:a", "stream", "next"),
    c.facet({ ref: "session:a", facet: "stream", cursor: "next" }),
    c.resolve("route:r", "w"),
    c.resolve({ route: "r", workspace: "w" }),
    c.resolve("inherit"),
    c.resolve({ inherit: true }),
    c.resolve("agent:a"),
    c.resolve({ agent: "agent:a" }),
  ]);
  for (let i = 0; i < results.length; i += 2) assertEquals(results[i], results[i + 1]);
  assertEquals(results[2], { ref: refs, source: "live" });
  assertEquals(calls, [
    [
      "query.batch",
      {
        queries: results,
        resolve: [
          null,
          null,
          null,
          null,
          null,
          null,
          ...results.slice(6).map((q, i) => (i < 2 ? { ...q, workspace: "w" } : q)),
        ],
      },
    ],
  ]);
});
