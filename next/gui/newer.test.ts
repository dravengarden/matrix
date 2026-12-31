import { readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { decodeResponse, Refusal } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const session = "n-open";
// Every object of the answer has a field that this page has never heard of.
const later = { later: { tag: "new" } };
const summary = {
  title: "open",
  created_ms: 1,
  changed_ms: 2,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 0,
  last: 1,
  session,
  provider: "codex",
  start: { tag: "ready", ...later },
  issue: { input_id: "options", state: "waiting", reason: "Waiting for the mode.", ...later },
  ...later,
};
const event = {
  position: 1,
  frame: JSON.stringify({
    type: "runtime",
    frame: { type: "worker_event", session_id: session, event: { event: "later" } },
  }),
  ...later,
};
const answers: Record<string, Json> = {
  list: { tag: "listing", sessions: [summary], ...later },
  history: {
    tag: "record",
    summary,
    items: [
      { prompt: "p", text: "lost", state: { tag: "unknown", attempt_id: "a", link: "/", ...later } },
      { prompt: "q", text: "next", state: { tag: "waiting", reason: { tag: "queued" } } },
    ],
    ...later,
  },
};
function service(): Service {
  return new Service(async (path, init) => {
    if (path === "/v1/watch") return new Response(JSON.stringify(later) + "\n");
    if (path === "/v1/transcript")
      return Response.json({ events: [event], first: 1, last: 1, ...later });
    const asked: unknown = readObject(init.body);
    const tag = typeof asked === "object" && asked !== null && "tag" in asked ? asked.tag : "";
    return Response.json(answers[String(tag)] ?? { tag: "stored" });
  });
}

test("a page goes on with a newer service and leaves out what it does not know", async () => {
  const messages: Json[] = [];
  const line = new Matrix(service());
  await line.connect((message) => messages.push(message));
  expect(messages.at(-1)?.["type"]).toBe("bootstrap_complete");
  const opened = JSON.stringify(await line.bootstrap(session));
  expect(opened).not.toContain("later");
  // Choosing again would not help behind a prompt with an unknown outcome.
  expect(opened).toContain("The last prompt has an unknown outcome.");
  expect(opened).not.toContain("Waiting for the mode.");
  const watch = line.watch(AbortSignal.timeout(1000));
  expect((await watch.next()).value).toBeNull();
});

test("known fields and everything the page sends stay checked", async () => {
  const wrong = { ...answers["list"], sessions: [{ ...summary, last: "1" }] };
  const read = new Service(async () => Response.json(wrong));
  expect((await read.command({ tag: "list" })).tag).toBe("unknown");
  let sent = 0;
  const write = new Service(async () => {
    sent += 1;
    return Response.json({});
  });
  expect((await write.command({ tag: "list", ...later })).tag).toBe("refused");
  expect(sent).toBe(0);
  // Only the reading side of the page is open for more.
  expect(decodeResponse(answers["list"])).toBeInstanceOf(Refusal);
});
