import { expect, test } from "bun:test";
import { activity } from "./activity.ts";

test("only a fresh task with an explicit stop offer can be stopped", async () => {
  const rows = [true, false].map((fresh, slot) => ({
    kind: "terminal", status: "running", position: 2, slot,
    changed: 3, fresh, stop: true, title: "Build",
  }));
  const client = activity(() => Promise.resolve(Response.json({
    worker: "worker", position: 4, rows, truncated: true,
  })));
  const data = await client.tasks("n-a", new AbortController().signal);
  expect(data.complete).toBe(false);
  expect(data.items.map((item) => item.stop_capability)).toEqual(["supported", "none"]);
  expect(data.items[1]?.task_id).toBe(JSON.stringify(["n-a", "worker", 2, 1]));
});
