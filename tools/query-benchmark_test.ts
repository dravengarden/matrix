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
  const { matrix } = createSdk(async (op: string, args: { queries: unknown[] }) => {
    calls.push([op, args]);
    return args.queries;
  });
  const q = { from: "agent", where: { state: "ok" }, take: 4 };
  const responses = await Promise.all([
    matrix.query(q),
    matrix.agent.find({ where: q.where, take: 4 }),
    matrix.cards.list({ kind: q.from, where: q.where, take: 4 }),
  ]);
  assertEquals(responses, [q, q, q]);
  assertEquals(calls, [["query.batch", { queries: [q, q, q] }]]);
  assertEquals(await matrix.session.get("s"), { ref: "session:s" });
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
