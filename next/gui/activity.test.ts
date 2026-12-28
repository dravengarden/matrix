import { expect, test } from "bun:test";
import { activity } from "./activity.ts";

test("activity waits for a live worker and checks again after hibernation", async () => {
  const requests: string[] = [];
  let live = false;
  const report = { worker: "epoch", position: 1, rows: [], truncated: false };
  const reader = activity(async (path) => {
    requests.push(path);
    return Response.json(report);
  }, (session) => live && session === "n-open");
  const read = (id = "n-open") => reader.list(id, new AbortController().signal);
  await expect(read()).rejects.toThrow("No live worker");
  live = true;
  await expect(read("n-other")).rejects.toThrow("No live worker");
  expect<unknown>(await read()).toEqual(report);
  live = false;
  await expect(read()).rejects.toThrow("No live worker");
  expect(requests).toEqual(["/v1/activity"]);
});
