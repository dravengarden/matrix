import cases from "./recorded.json";
import worker from "../worker";
import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { decodeCommand, Refusal } from "../contract.generated";
import { view } from "../rules";

test("empty facts are no digest", () => {
  const input = decodeCommand({ nowMs: 1, facts: [] });
  assert(!(input instanceof Refusal));
  assertEquals(view(input), {
    tag: "digest",
    value: {
      schema: "matrix.signal-digest/v1",
      status: "no_digest",
      coverage_complete: false,
      findings: [],
    },
  });
});

test("reject malformed, oversized and mixed requests, including a measurement sent to replay", async () => {
  const post = (path: string, body: string) =>
    worker.fetch(new Request("https://view.invalid/" + path, { method: "POST", body }));
  assertEquals((await post("view", "{")).status, 422);
  assertEquals((await post("view", "x".repeat(1048577))).status, 413);
  const locks = {
    tag: "locks",
    metric: "sqlite.lock.hold.duration",
    stat: "sum",
    complete: true,
    groups: [{ pool: "main", fingerprint: "a", count: 2, sum_ns: 125000000 }],
  };
  assertEquals(
    (await post("view", JSON.stringify({ facts: [locks, locks], nowMs: 1 }))).status,
    422,
  );
  assertEquals(
    (
      await post(
        "transition",
        JSON.stringify({
          snapshot: { state: null, version: 0, actorId: "signal-views:test" },
          op_id: "query",
          input: { facts: [locks], nowMs: 1 },
        }),
      )
    ).status,
    422,
  );
});

for (const sample of cases) {
  test("POST /view " + sample.case, async () => {
    const response = await worker.fetch(
      new Request("https://view.invalid/view", {
        method: "POST",
        body: JSON.stringify(sample.command),
      }),
    );
    assertEquals(response.status, 200);
    assertEquals(await response.json(), sample.answer);
  });
}
