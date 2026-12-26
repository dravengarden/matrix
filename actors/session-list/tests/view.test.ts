import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import samples from "./replay.json";
import worker from "../worker.ts";

function post(command: unknown): Promise<Response> {
  return worker.fetch(
    new Request("https://pack.invalid/view", {
      method: "POST",
      body: JSON.stringify(command),
    }),
  );
}

for (const turn of samples.turns) {
  test("view bytes " + turn.opId, async () => {
    const reply = await post({ nowMs: turn.nowMs, ...turn.input });
    if (typeof turn.expect === "string") {
      assertEquals(reply.status, 422);
      return;
    }
    assertEquals(reply.status, 200);
    assertEquals(await reply.text(), JSON.stringify(turn.expect.events[0]));
  });
}

test("ambiguous rows, private fields and unsafe clock sums are refused", async () => {
  const row = {
    id: "one",
    title: "test",
    status: "busy",
    pinned: false,
    failed: false,
    paused: false,
    schedules: [],
    generation: "current",
    updating: false,
  };
  const offer = {
    version: "next",
    digest: "next",
    when_idle: false,
    on_open: false,
    remaining_ms: 1,
  };
  for (const sessions of [[row, row], [{ ...row, owner: "hidden" }], [{ ...row, offer }]]) {
    const reply = await post({
      nowMs: Number.MAX_SAFE_INTEGER,
      facts: [{ order: ["one"], sessions, left_out: [] }],
    });
    assertEquals(reply.status, 422);
  }
});
