import { readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { array, record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const WAITING = "Waiting for a signed floor observation";
async function row(reason: string, change: Json = {}): Promise<unknown> {
  const listed = {
    session: "n-a", title: "A", provider: "antigravity", project: "demo", created_ms: 1, changed_ms: 1, last: 0,
    activity: "idle", approvals: 0, questions: 0, queued: 0, start: { tag: "ready" },
    issue: { input_id: "floor", state: "held", reason }, ...change,
  };
  const it = new Matrix(new Service((_path, init) => {
    const asked: unknown = typeof init.body === "string" ? readObject(init.body) : undefined;
    return Promise.resolve(record(asked) && asked["tag"] === "list"
      ? Response.json({ tag: "listing", sessions: [listed] })
      : new Response(null, { status: 404 }));
  }));
  const sent: Json[] = [];
  await it.connect((message) => sent.push(message), {});
  const rows = sent.findLast((message) => message["type"] === "sessions")?.["sessions"];
  it.close();
  return array(rows) ? rows[0] : undefined;
}

// The page lists its sessions right after a restart, before the Machine has
// proved its network. No notice follows, so the text would stay.
test("an idle session does not warn about the network check of its Machine", async () => {
  const shown = await row(WAITING);
  expect(shown).toMatchObject({ id: "n-a" });
  expect(shown).not.toHaveProperty("resource_wait");
});

test("a queued prompt waits for the network check as in the old page", async () => {
  const wait = { resource_wait: "waiting for the Machine network check", resource_wait_kind: "transient" };
  expect(await row(WAITING, { queued: 1 })).toMatchObject(wait);
  expect(await row(WAITING, { start: { tag: "held", reason: WAITING } })).toMatchObject(wait);
});

test("a refusal that does not end by itself stays a warning for a queued prompt", async () => {
  const reason = "The floor digest does not match the configured file";
  const shown = await row(reason, { queued: 1 });
  expect(shown).toMatchObject({ resource_wait: reason });
  expect(shown).not.toHaveProperty("resource_wait_kind");
});
