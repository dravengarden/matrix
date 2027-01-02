import { fieldAt, readObject } from "./fixture/inspect.ts";
import { test, expect } from "bun:test";
import { Children } from "./children.ts";
import { inspect } from "./paths.ts";
import { tasks } from "./tasks.ts";
import type { Call } from "./service.ts";

test("task list keeps unrelated work and stop binds the displayed assignment to its session", async () => {
  const writes: unknown[] = [];
  const row = { kind: "subagent", status: "running", position: 3, slot: 0, title: "work", changed: 4, fresh: true, stop: true };
  const call: Call = async (path, init) => {
    if (path === "/v1/activity") return Response.json({ worker: "epoch", position: 9, truncated: true,
      rows: [row, { ...row, slot: 1 }, { ...row, position: 4, fresh: false }] });
    writes.push(readObject(init.body));
    return new Response(null, { status: 202 });
  };
  const children = new Children(call);
  children.remember("n-a", { sessionUpdate: "cowboy_subagent", sessionId: "a" }, { worker: "epoch", position: 8, sequence: 3 });
  const root = "https://fixture.invalid/api/sessions/n-a/tasks";
  expect(await inspect(new Request(root))).toBe("new");
  const list: unknown = await (await tasks(new Request(root), call, children, () => true)).json();
  expect(list).toMatchObject({ complete: false, active_count: 2, items: [
    { stop_capability: "supported" }, { stop_capability: "none" },
  ] });
  const stop = (slot: number) => new Request(root + "/" + fieldAt(list, "items", 0, "task_id") + "/stop", {
    method: "POST", body: JSON.stringify({ operation_id: "op-one", expected_target: {
      delivery_worker_epoch: "epoch", assignment_generation: slot, turn_seq: 3, delivery_turn_id: null,
    } }),
  });
  expect(await inspect(stop(1))).toBe("new");
  expect((await tasks(stop(0), call, children)).ok).toBe(false);
  expect((await tasks(stop(1), call, children)).status).toBe(202);
  expect(writes).toEqual([{ session: "n-a", worker: "epoch", position: 3, slot: 1, operation: "op-one" }]);
});

test("a finished child keeps its line with the recorded time of its end", async () => {
  const looked: unknown[] = [];
  const update = (child: string, more: object) => ({ sessionUpdate: "cowboy_subagent", sessionId: child, title: "Check part 1", ...more });
  const done = update("a", { state: "idle", stopReason: "end_turn" });
  const call: Call = async (path, init) => {
    if (path === "/v1/activity") return Response.json({ worker: "epoch", position: 9, truncated: false, rows: [] });
    looked.push(readObject(init.body));
    return Response.json({ more: false, events: [{ position: 8, worker: "epoch", sequence: 5, changed: 77, data: JSON.stringify(done) }] });
  };
  const children = new Children(call);
  const target = { worker: "epoch", position: 4, sequence: 3 };
  children.remember("n-a", update("a", { state: "running" }), target);
  children.remember("n-a", update("b", { state: "running" }), target);
  children.remember("n-a", update("c", { state: "idle", stopReason: null }), target);
  const read = async (): Promise<unknown> =>
    (await tasks(new Request("https://fixture.invalid/api/sessions/n-a/tasks"), call, children, () => true)).json();
  expect(await read()).toMatchObject({ items: [] });
  children.remember("n-a", done, { ...target, position: 8, sequence: 5 });
  const line = { active_count: 0, items: [{ aliases: ["a"], kind: "subagent", status: "done", title: "Check part 1", ended_at_ms: 77, stop_capability: "none" }] };
  expect(await read()).toMatchObject(line);
  expect(await read()).toMatchObject(line);
  expect(looked).toEqual([{ session: "n-a", ids: ["a"] }]);
});

import { noneYet } from "./none.ts";

test("failure acknowledgement stays device-local without an account writer", async () => {
  const path = "/api/sessions/n-a/tasks/acknowledge";
  expect(await inspect(new Request("https://fixture.invalid" + path, { method: "POST" }))).toBe("refused");
  expect(noneYet("POST", path)?.status).toBe(404);
  expect(noneYet("POST", path.replace("n-a", "sess-a"))).toBeUndefined();
});

test("a background read allows no current report without inventing an empty task list", async () => {
  const sent: string[] = [];
  const call: Call = async (_, init) => {
    sent.push(new Headers(init.headers).get("matrix-reads") ?? "");
    return new Response(null, { status: 204 });
  };
  const request = new Request("https://fixture.invalid/api/sessions/n-a/tasks");
  const children = new Children(call);
  expect((await tasks(request, call, children)).status).toBe(409);
  expect(sent).toEqual([]);
  const report = await tasks(request, call, children, (session) => session === "n-a");
  expect(sent).toEqual(["activity_absent"]);
  expect(report.status).toBe(409);
  expect(await report.json()).not.toHaveProperty("items");
});
