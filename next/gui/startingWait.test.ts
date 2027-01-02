import { matcher, readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { array, record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

async function session(start: Json, change: Json = {}) {
  const listed = {
    session: "n-a", title: "A", provider: "codex", project: "demo", created_ms: 1, changed_ms: 1, last: 0,
    activity: "idle", approvals: 0, questions: 0, queued: 1,
    start, ...change,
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
  const row = array(rows) ? rows[0] : undefined;
  it.close();
  return row;
}

test("a starting worker is shown as progress", async () => {
  const row = await session({ tag: "starting", attempt_id: "a", reason: "Waiting for worker readiness." });
  expect(row).toMatchObject({ status: "starting", next_wait_step: "Starting the agent" });
  // Without this field web/src/outgoingDelivery.ts says "Starting the agent…" beside a spinner.
  expect(row).not.toHaveProperty("resource_wait");
});

test("automatic steps do not ask the owner to manage the account", async () => {
  for (const [tag, reason, step] of [
    ["held", "Preparing the session Git worktree on the Machine.", "Preparing the Git worktree"],
    ["held", "Waiting for login confirmation before starting.", "Waiting for sign-in confirmation"],
    ["waiting", "Waiting to restart after hibernation.", "Waking the agent"],
    ["waiting", "Waiting for start pacing. Next check in 500 ms.", "Waiting for the next start slot"],
  ] as const) {
    expect(await session({ tag, reason })).toMatchObject({
      next_wait_step: step, resource_wait_kind: "transient", resource_wait: reason,
    });
  }
});

test("failure, manual recovery and mixed holds keep the warning and details", async () => {
  for (const reason of [
    "Worktree preparation failed. Fix the cause and retry with the issue ID.",
    "session Pack unavailable",
    "Worker Machine offline. Reconnect it to verify the worker.",
    "stopped, waiting for a person to resume",
    "the queue is paused",
    "Account is on hold.",
  ]) {
    const row = await session(
      { tag: "held", reason: "Preparing the session Git worktree on the Machine." },
      { issue: { input_id: "test", state: "held", reason } },
    );
    expect(row).toMatchObject({ resource_wait: matcher(expect.stringContaining(reason)) });
    expect(row).not.toHaveProperty("next_wait_step");
    expect(row).not.toHaveProperty("resource_wait_kind");
  }
});

// Every normal sleep is unconfirmed for a moment. That was an orange notice
// with an account action over an idle session.
test("a session going to sleep is a step for a waiting prompt and a notice of its own only when it lasts", async () => {
  const issue = { input_id: "end:idle:n-a:3", state: "waiting", reason: "The session is going to sleep. A message sent now is kept and wakes it again." };
  const idle = await session({ tag: "ready" }, { queued: 0, issue });
  expect(idle).not.toHaveProperty("resource_wait");
  expect(idle).not.toHaveProperty("next_wait_step");
  expect(await session({ tag: "ready" }, { issue })).toMatchObject({
    next_wait_step: "Going to sleep, then sending your message", resource_wait_kind: "transient",
  });
  const late = { ...issue, state: "held", reason: "The Machine is disconnected." };
  expect(await session({ tag: "ready" }, { queued: 0, issue: late }))
    .toMatchObject({ resource_wait: late.reason, resource_wait_scope: "session" });
  expect(await session({ tag: "ready" }, { issue: late })).toMatchObject({
    resource_wait: late.reason + " Your message is kept and sent after that.", resource_wait_scope: "session",
  });
});
