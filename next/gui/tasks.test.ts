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
