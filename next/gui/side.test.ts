import { expect, test } from "bun:test";
import { SideQuestions } from "./side.ts";
import type { Json } from "./wire.ts";

const request = { request_id: "op-one", conversation_id: "tab", question: "Why?", history: [] };

for (const operation of ["op-one", "different"]) {
  test("a lost side reply only reads the original receipt, observed " + operation, async () => {
    const posts: unknown[] = [];
    const events: Json[] = [];
    const side = new SideQuestions(async (path, init) => {
      const body: Json = JSON.parse(String(init.body));
      posts.push(body);
      if (path === "/v1/side") throw new Error("lost");
      return Response.json(body["operation"] ? { state: "answered", operation, question: "Why?", answer: "Because" }
        : { state: "ready", worker: "epoch" });
    });
    await side.probe("n-a", () => {});
    expect(posts).toHaveLength(0);
    side.reset(true);
    await side.probe("n-a", () => {});
    expect(side.capabilities("n-a")).toMatchObject({ supported: true, multi_turn: false });
    await Promise.all([1, 2].map(() => side.ask("n-a", request, (e) => events.push(e))));
    expect(posts).toEqual([{ session: "n-a" }, { session: "n-a", worker: "epoch", operation: "op-one", question: "Why?" },
      { session: "n-a", operation: "op-one" }]);
    expect(events).toMatchObject([{ type: "btw_event", session_id: "n-a", conversation_id: "tab", request_id: "op-one",
      event: operation === "op-one" ? { kind: "completed", answer: "Because" } : { kind: "error" } }]);
  });
}
