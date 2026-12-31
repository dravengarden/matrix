import { expect, test } from "bun:test";
import { array, record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

// A normal worker start is progress, not a wait that needs attention.
test("a starting worker is shown as progress", async () => {
  const listed = {
    session: "n-a", title: "A", provider: "codex", project: "demo", created_ms: 1, changed_ms: 1, last: 0,
    activity: "idle", approvals: 0, questions: 0, queued: 1,
    start: { tag: "starting", attempt_id: "a", reason: "Waiting for worker readiness." },
  };
  const it = new Matrix(new Service((_path, init) => {
    const asked: unknown = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
    return Promise.resolve(record(asked) && asked["tag"] === "list"
      ? Response.json({ tag: "listing", sessions: [listed] })
      : new Response(null, { status: 404 }));
  }));
  const sent: Json[] = [];
  await it.connect((message) => sent.push(message), {});
  const rows = sent.findLast((message) => message["type"] === "sessions")?.["sessions"];
  const row = array(rows) ? rows[0] : undefined;
  expect(row).toMatchObject({ status: "starting" });
  // Without this field web/src/outgoingDelivery.ts says "Starting the agent…" beside a spinner.
  expect(row).not.toHaveProperty("resource_wait");
  it.close();
});
