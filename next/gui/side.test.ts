import { readObject, objectValue } from "./fixture/inspect.ts";
import { isTruthy } from "./truth.ts";
import { expect } from "bun:test";
import { test } from "./fixture/time.ts";
import { SideQuestions } from "./side.ts";
import type { Json } from "./wire.ts";

const request = { request_id: "op-one", conversation_id: "tab", question: "Why?", history: [] };

for (const operation of ["op-one", "different"]) {
  test("a lost side reply only reads the original receipt, observed " + operation, async () => {
    const posts: unknown[] = [];
    const events: Json[] = [];
    const side = new SideQuestions(async (path, init) => {
      const body: Json = readObject(init.body);
      posts.push(body);
      if (path === "/v1/side") throw new Error("lost");
      return Response.json(isTruthy(body["operation"]) ? { state: "answered", operation, question: "Why?", answer: "Because" }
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

test("history, progress and cancellation belong to one advertised worker and question", async () => {
  const history = [{ question: "Before?", answer: "Yes" }];
  const writes: unknown[] = [];
  const events: Json[] = [];
  let stopped = false;
  const questions = new SideQuestions(async (path, init) => {
    const body: Json = readObject(init.body);
    if (path === "/v1/side/read") {
      if (!isTruthy(body["operation"])) return Response.json({ state: "ready", worker: "w", multi_turn: true, streaming: true, cancel: true });
      return Response.json({ question: request.question, operation: request.request_id,
        ...(stopped ? { state: "refused", cancelled: true } : { state: "pending", partial: "part" }) });
    }
    writes.push(body);
    if (path === "/v1/side/control") stopped = true;
    return new Response(null, { status: 202 });
  });
  questions.reset(true, () => true);
  await questions.probe("n-a", () => {});
  await questions.ask("n-a", { ...request, history }, e => {
    events.push(e);
    if ((objectValue(e["event"]))["kind"] === "delta") {
      questions.cancel("n-a", { ...request, request_id: "other" });
      questions.cancel("n-a", request);
    }
  });
  expect(writes).toEqual([
    { session: "n-a", operation: "op-one", worker: "w", question: "Why?", history },
    { session: "n-a", operation: "op-one", worker: "w", discard: false },
  ]);
  expect(events.map(e => e["event"])).toEqual([{ kind: "delta", text: "part" }, { kind: "cancelled" }]);
});
