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
    side.reset(true, () => true);
    await side.probe("n-a", () => {});
    expect(side.capabilities("n-a")).toMatchObject({ supported: true, multi_turn: false });
    await Promise.all([1, 2].map(() => side.ask("n-a", request, (e) => events.push(e))));
    expect(posts).toEqual([{ session: "n-a" }, { session: "n-a", worker: "epoch", operation: "op-one", question: "Why?" },
      { session: "n-a", operation: "op-one" }]);
    expect(events).toMatchObject([{ type: "btw_event", session_id: "n-a", conversation_id: "tab", request_id: "op-one",
      event: operation === "op-one" ? { kind: "completed", answer: "Because" } : { kind: "error" } }]);
  });
}

test("a disconnect settles the matching panel once and the later reply cannot change it", async () => {
  const events: Json[] = [];
  const side = new SideQuestions(async (path) =>
    path === "/v1/side" ? new Response(null, { status: 202 }) : Response.json({ state: "ready", worker: "one" }));
  side.reset(true, () => true);
  await side.probe("n-a", () => {});
  const sent = side.ask("n-a", request, (event) => events.push(event));
  side.reset(false);
  await sent;
  expect(events).toMatchObject([{ request_id: "op-one", event: { kind: "error" } }]);
});

test("a worker arriving during the probe cooldown is discovered without another message", async () => {
  let reads = 0;
  const side = new SideQuestions(async () =>
    Response.json(++reads === 1 ? { state: "ready" } : { state: "ready", worker: "two" }), 25);
  side.reset(true, () => true);
  const ready = Promise.withResolvers<void>();
  await side.probe("n-a", ready.resolve);
  await side.probe("n-a", ready.resolve);
  await side.probe("n-a", ready.resolve);
  await ready.promise;
  expect(reads).toBe(2);
  expect(side.capabilities("n-a")).toMatchObject({ supported: true });
  side.reset(false);
});
