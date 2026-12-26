import { test, expect } from "bun:test";
import recorded from "./oracle.json";
import worker from "../worker.ts";

function request(input: unknown): Promise<Response> {
  return worker.fetch(
    new Request("https://view.invalid/view", {
      method: "POST",
      body: JSON.stringify({ nowMs: 1, facts: [input] }),
    }),
  );
}

test("display_folder and project_folders_value agree through the complete worker", async () => {
  expect(recorded.length).toBe(6);
  for (const row of recorded) {
    const response = await request(row.input);
    expect(response.status).toBe(200);
    expect(await response.text()).toBe(row.bytes);
  }
});

test("no owner identities or oversized snapshots", async () => {
  const row = { id: "visible", name: "x", project: null, parent: null, position: 0 };
  const snapshot = { placement: {}, queries: [] };
  for (const folders of [
    [{ ...row, owner: "other" }],
    [{ ...row, name: "🦀".repeat(81) }],
    Array.from({ length: 513 }, () => row),
  ]) {
    expect((await request({ ...snapshot, folders })).status).toBe(422);
  }
});
