import { test } from "bun:test";
import { assert, assertEquals } from "../tools/test-assert.ts";
import { observe } from "./compare.ts";

test("comparison records refusal bytes and status without consuming the reply", async () => {
  const replies: string[] = [];
  for (const [status, body] of [
    [422, "a"],
    [422, "b"],
    [200, "b"],
  ] as const) {
    const send = observe(async () => new Response(body, { status }), replies);
    assertEquals(await (await send(new Request("https://pack.invalid"))).text(), body);
  }
  assertEquals(replies.length, 3);
  assert(new Set(replies).size === 3);
});
