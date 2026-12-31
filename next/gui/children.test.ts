import { readObject } from "./fixture/inspect.ts";
import { decodeEvent, Refusal } from "../crates/service/contract.generated.ts";
import { test, expect } from "bun:test";
import { Children } from "./children.ts";
import { shown } from "./wire.ts";

test("observed events stay out of the parent and retain a worker gap in the child", async () => {
  const u = { sessionUpdate: "cowboy_subagent_event", childSessionId: "item", dropped: 2,
    update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "child reply" } } };
  const frame = JSON.stringify({ type: "runtime", frame: { type: "worker_event", session_id: "n-a",
    event: { event: "update", update: u } } });
  const event = decodeEvent({ frame, position: 4 });
  if (event instanceof Refusal) throw new Error("Invalid fixture");
  expect(shown("n-a", event)).toEqual({ tag: "nothing" });
  const client = new Children((path, init) => {
    expect(path).toBe("/v1/children/read");
    expect(readObject(init.body)).toEqual({ session: "n-a", child: "item", after: 3 });
    return Promise.resolve(Response.json({ events: [
      { position: 4, sequence: 3, worker: "one", changed: 42, data: JSON.stringify(u) },
    ], more: true }));
  });
  const response = await client.read(new Request("https://fixture.invalid/api/sessions/n-a/subagents/item/transcript?after_seq=6"));
  expect(await response.json()).toMatchObject({ more_after: true, events: [
    { seq: 7, update: { sessionUpdate: "cowboy_observation_gap" } }, { seq: 8, update: u.update },
  ] });
});

test("a stop carries only the newest observed worker assignment", async () => {
  const requests: unknown[] = [];
  const client = new Children((path, init) => {
    expect(path).toBe("/v1/activity/stop");
    requests.push(readObject(init.body));
    return Promise.resolve(new Response(null, { status: 202 }));
  });
  const u = { sessionUpdate: "cowboy_subagent", sessionId: "id" };
  client.remember("n-a", u, { position: 12, worker: "new", sequence: 3 });
  client.remember("n-a", u, { position: 7, worker: "old", sequence: 7 });
  await expect(client.stop("n-b", "id")).rejects.toThrow("No observed assignment");
  await client.stop("n-a", "id");
  expect(requests).toMatchObject([{ session: "n-a", worker: "new", position: 3, slot: 0 }]);
});
