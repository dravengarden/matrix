import { readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { array, record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const row = {
  session: "n-a", title: "A", provider: "codex", project: "demo", created_ms: 1, changed_ms: 1, last: 0,
  activity: "idle", approvals: 0, questions: 0, queued: 0, start: { tag: "ready" },
};
const worker = (state: string) => ({ ...row, worker: { attempt_id: "a", state } });

test("the list alone tells a sleeping session, also when it wakes, and an older service tells none", async () => {
  let listed: Json = worker("ended");
  let details = 0;
  const it = new Matrix(new Service((_path, init) => {
    const asked: unknown = typeof init.body === "string" ? readObject(init.body) : undefined;
    if (record(asked) && asked["tag"] === "list")
      return Promise.resolve(Response.json({ tag: "listing", sessions: [listed] }));
    if (record(asked) && asked["tag"] === "history") details++;
    return Promise.resolve(new Response(null, { status: 404 }));
  }));
  const sent: Json[] = [];
  const shown = () => {
    const rows = sent.findLast((message) => message["type"] === "sessions")?.["sessions"];
    return array(rows) && record(rows[0]) ? rows[0]["status"] : undefined;
  };
  await it.connect((message) => sent.push(message), {});
  expect(shown()).toBe("exited");
  // The list names no worker which runs. Nothing new came, so it sleeps on.
  listed = row;
  await it.refresh(new AbortController().signal);
  expect(shown()).toBe("exited");
  listed = { ...row, last: 3 };
  await it.refresh(new AbortController().signal);
  expect(shown()).toBe("running");
  expect(details).toBe(0);
  it.close();
});
