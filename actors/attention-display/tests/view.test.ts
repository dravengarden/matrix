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
