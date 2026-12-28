import { expect, test } from "bun:test";
import { activity } from "./activity.ts";
import { Children } from "./children.ts";
import type { Call } from "./service.ts";

test("activity keeps tasks outside the exact transcript assignment", async () => {
  const row = { kind: "subagent", status: "running", title: "Read", position: 3,
    slot: 0, changed: 5, fresh: true, stop: true } as const;
  const rows = [row, { ...row, position: 7 }, { ...row, slot: 1 }, { ...row, kind: "terminal" }] as const;
  const call: Call = () => Promise.resolve(Response.json({
    worker: "one", position: 8, rows, truncated: false,
  }));
  const children = new Children(call);
  const list = async (session: string): Promise<readonly unknown[]> => (await activity(call, (s, w) =>
    children.assignments(s, w)).list(session, new AbortController().signal)).rows;
  const update = { sessionUpdate: "cowboy_subagent", sessionId: "reader" };
  children.remember("n-a", update, { position: 7, worker: "one", sequence: 3 });
  children.remember("n-a", { ...update, sessionId: "other" }, { position: 9, worker: "two", sequence: 7 });
  expect(await list("n-a")).toEqual(rows.slice(1));
  expect(await list("n-b")).toEqual(rows);
});
