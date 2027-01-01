import { expect, test } from "bun:test";
import { array, record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const parent = {
  session: "n-parent",
  provider: "codex",
  title: "Parent",
  start: { tag: "ready" },
  activity: "idle",
  created_ms: 1,
  changed_ms: 2,
  last: 0,
  approvals: 0,
  questions: 0,
  queued: 0,
};
const call = { id: "c-proof", purpose: "review", state: "unclear", notice: "queued" };
const child = { ...parent, session: "n-child", parent: parent.session, call, title: "Child" };
const prompt = "notice:c-proof";
const text = "Call c-proof ended: unclear, a person must look. Read it with calls.result.";
const line = "[Matrix] Managed call c-proof (Child) finished: unclear. Read it with calls.result.";
const entry = {
  prompt,
  text,
  origin: { call: call.id, child: child.session },
  state: { tag: "ended", reason: "done" },
};
function obj(value: unknown): Json {
  if (!record(value)) throw new Error("missing row");
  return value;
}
function rows(value: unknown): Json[] {
  if (!array(value)) throw new Error("missing rows");
  return value.map(obj);
}
function fixture(prompt = "notice:c-proof", echo = "untrusted echo") {
  const data: { sessions: Json[]; items: Json[]; count: number } = {
    sessions: [parent, child],
    items: [entry],
    count: 1,
  };
  const messages: Json[] = [];
  const line = new Matrix(
    new Service(async (path, init) => {
      const body = obj(JSON.parse(typeof init.body === "string" ? init.body : ""));
      if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: data.sessions });
      if (body["tag"] === "history")
        return Response.json({
          tag: "record",
          summary: data.sessions.find((s) => s["session"] === body["session"]),
          items: data.items,
        });
      if (path !== "/v1/transcript") throw new Error("Unexpected write");
      const events = Array.from({ length: data.count }, (_, index) => ({
        position: index + 1,
        prompt,
        frame: JSON.stringify({
          type: "runtime",
          frame: {
            type: "worker_event",
            session_id: parent.session,
            worker_epoch: "epoch",
            runtime_seq: index + 1,
            event: {
              event: "update",
              update: {
                sessionUpdate: "user_message_chunk",
                content: { type: "text", text: echo },
              },
            },
          },
        }),
      })).filter((e) => e.position > Number(body["after"] ?? 0));
      return Response.json({ first: data.count === 0 ? 0 : 1, last: data.count, events });
    }),
  );
  return {
    data,
    line,
    messages,
    async connect() {
      await line.connect((m) => messages.push(m));
      return rows(messages[0]?.["sessions"]);
    },
    async snapshot() {
      return rows((await line.bootstrap(parent.session))?.["messages"]);
    },
  };
}
test("the folded child carries attention and clears unclear after a decision", async () => {
  const f = fixture();
  const list = await f.connect();
  expect(list[1]).toMatchObject({
    parent_session_id: "n-parent",
    parent_relation: "spawned",
    attention: { approvals: 0, questions: 0, other: 1 },
  });
  // The row keeps its own title. The mark and its reason tell the state.
  expect(list[1]?.["title"]).toBe(child.title);
  expect(list[1]?.["resource_wait"]).toMatch(/unclear/i);
  f.data.sessions = [parent, { ...child, call: { ...call, state: "finished" } }];
  await f.line.changed(child.session);
  const row = obj(f.messages.find((m) => m["type"] === "session_updated")?.["session"]);
  expect(row["attention"]).toBeUndefined();
  expect(JSON.stringify(row)).not.toMatch(/unclear/i);
});
test("a held child asks for a person, a foreign parent never becomes a link", async () => {
  const f = fixture();
  f.data.sessions = [
    parent,
    { ...child, call: { ...call, state: "needs_person", notice: "owed", notice_reason: "Some are kept for people." } },
    { ...child, session: "n-other", parent: "old" },
  ];
  const list = await f.connect();
  expect(list[1]?.["resource_wait"]).toContain("Call needs a person.");
  expect(list[1]?.["resource_wait"]).toMatch(/notice.*pending/i);
  expect(list[1]?.["resource_wait"]).toContain("kept for people");
  expect(list[2]?.["parent_session_id"]).toBeUndefined();
});
test("a held child without a notice reason shows only the call status", async () => {
  const f = fixture();
  f.data.sessions = [parent, { ...child, call: { ...call, state: "needs_person", notice: "owed" } }];
  const list = await f.connect();
  expect(list[1]?.["resource_wait"]).toBe("Call needs a person.");
});
test("a queued notice says why it waits, and nothing while it is on its way", async () => {
  const f = fixture();
  const queued = { ...call, state: "finished", notice: "queued" };
  f.data.sessions = [
    parent,
    { ...child, call: { ...queued, notice_reason: "It could not be sent and is tried again by itself." } },
    { ...child, session: "n-other", call: queued },
  ];
  const list = await f.connect();
  expect(list[1]?.["resource_wait"]).toContain("Call notice pending. It could not be sent");
  expect(JSON.stringify(list[2])).not.toMatch(/notice/i);
});
function checkNotice(envelope: unknown, source = "managed_call", said = line) {
  const row = obj(envelope);
  // A message of the owner has an ID here, and a notice has none.
  expect(row["cmid"]).toBeUndefined();
  expect(obj(row["update"])).toMatchObject({
    sessionUpdate: "user_message_chunk", content: { type: "text", text: said },
    promptOrigin: { actor: "cowboy", source }, autoResumed: true,
  });
}
const ended = "[Matrix] Session n-peer (Build) finished the turn for your message agent-1: EndTurn.";
for (const [name, item, echo] of [
  ["now", { prompt: "notice:w-1", text: ended, origin: { call: "w-1", child: "n-peer" } }, "untrusted echo"],
  ["from a service that names no origin", { prompt: "notice:w-1", text: ended }, "untrusted echo"],
  // Delivered long ago: such a service leaves the text to the conversation.
  ["from a service that leaves out its text", { prompt: "notice:w-1", text: "" }, ended],
] as const)
  test(`the end of another session is never the owner's message, ${name}`, async () => {
    const f = fixture(item.prompt, echo);
    f.data.items = [{ ...item, state: { tag: "delivered", reply: "" } }];
    await f.connect();
    checkNotice(rows((await f.snapshot())[0]?.["events"])[0], "session_notice", ended);
  });
test("the end of a call whose row is gone still reads as one line", async () => {
  const f = fixture();
  f.data.sessions = [parent];
  f.data.items = [{ prompt, text, state: entry.state }];
  await f.connect();
  checkNotice(rows((await f.snapshot())[0]?.["events"])[0], "managed_call", line.replace(" (Child)", ""));
});
test("history and snapshot show the recorded notice once even after repeated echoes", async () => {
  const f = fixture();
  f.data.count = 2;
  await f.connect();
  const snapshot = await f.snapshot();
  for (const window of [snapshot[0], await f.line.older(parent.session, 3)]) {
    const events = rows(window?.["events"]);
    expect(events).toHaveLength(1);
    checkNotice(events[0]);
  }
});
test("live notice uses newly committed origin and never turns into an editable draft", async () => {
  const f = fixture();
  f.data.count = 0;
  f.data.items = [];
  await f.connect();
  await f.snapshot();
  f.data.items = [{ ...entry, state: { tag: "kept", reason: "not sent" } }];
  f.data.count = 1;
  await f.line.changed(parent.session);
  checkNotice(f.messages.find((m) => m["type"] === "event")?.["envelope"]);
  expect(obj(f.messages.at(-1)?.["value"])["drafts"]).toEqual([]);
});
test("a message of the owner stays one, even with the words of a notice", async () => {
  const f = fixture("mine");
  f.data.sessions = [parent];
  f.data.items = [{ prompt: "mine", text, state: entry.state }];
  const list = await f.connect();
  expect(JSON.stringify(list)).toBe(
    JSON.stringify([
      {
        id: "n-parent",
        provider: "codex",
        machine_id: "local",
        cwd: "",
        workspace_name: "codex",
        title: "Parent",
        created_at_ms: 1,
        status: "running",
        origin: "web",
      },
    ]),
  );
  const events = rows((await f.snapshot())[0]?.["events"]);
  expect(events[0]).toMatchObject({
    cmid: "mine",
    update: { sessionUpdate: "user_message_chunk", promptOrigin: { actor: "human" } },
  });
});
test("a notice kept without an echo stays readable outside drafts", async () => {
  const f = fixture();
  f.data.count = 0;
  f.data.items = [{ ...entry, state: { tag: "kept", reason: "not sent" } }];
  await f.connect();
  const snapshot = await f.snapshot();
  expect(JSON.stringify(snapshot)).toContain(text);
  expect(obj(snapshot.find((m) => m["type"] === "sync_patch")?.["value"])["drafts"]).toEqual([]);
});

test("the calls of a session come from the list, the reply from its history", async () => {
  const f = fixture();
  const seen = { ...parent, calls: true };
  const options = [{ id: "model", currentValue: "m-1" }];
  const done = { ...child, session: "n-done", options, call: { ...call, id: "c-done", state: "finished" } };
  const foreign = { ...child, session: "n-other", parent: "n-else", call: { ...call, id: "c-other" } };
  f.data.sessions = [parent, child];
  await f.connect();
  expect((await f.line.calls({ session: "n-parent" })).status).toBe(404);
  f.data.sessions = [seen, child, done, foreign];
  await f.connect();
  const list = rows(obj(await (await f.line.calls({ session: "n-parent" })).json())["calls"]);
  expect(list.map((row) => [row["call_id"], row["state"], row["child_session_id"]])).toEqual([
    ["c-proof", "waiting_input", "n-child"],
    ["c-done", "completed", "n-done"],
  ]);
  expect(list[1]).toMatchObject({ labels: { title: "Child" }, configuration: { model: "m-1" } });
  f.data.items = [{ prompt: "p", text: "Go", state: { tag: "delivered", reply: "Found it" } }];
  const one = async (id: string) => f.line.calls({ session: "n-parent", call: id });
  const detail = obj(obj(await (await one("c-done")).json())["call"]);
  expect(detail["result"]).toEqual({ text: "Found it" });
  expect(obj(obj(await (await one("c-proof")).json())["call"])["result"]).toBeNull();
  expect((await one("c-other")).status).toBe(404);
});

const from = { prompt: "agent-1", text: "Please look", from_session: "n-peer", state: { tag: "running" } };
function checkPeer(envelope: unknown): void {
  const update = obj(obj(envelope)["update"]);
  expect(obj(envelope)["cmid"]).toBe(from.prompt);
  expect(update["promptOrigin"]).toEqual({ actor: "cowboy", source: "agent_message" });
  expect(update["autoResumed"]).toBe(true);
}
test("a message of another session is never shown as one of the owner", async () => {
  const f = fixture(from.prompt);
  f.data.items = [from, { ...from, prompt: "agent-2", state: { tag: "waiting", reason: { tag: "queued" } } },
    { prompt: "mine", text: "Mine", state: { tag: "waiting", reason: { tag: "queued" } } }];
  await f.connect();
  const snapshot = await f.snapshot();
  checkPeer(rows(snapshot[0]?.["events"])[0]);
  const queue = rows(obj(snapshot.find((m) => m["type"] === "sync_patch")?.["value"])["queue"]);
  expect(queue.map((row) => [row["id"], row["cmid"], row["origin"]])).toEqual([
    ["agent-2", "agent-2", { kind: "peer", from_session: "n-peer" }],
    ["mine", "mine", { kind: "owner" }],
  ]);
});
test("a live message of another session waits for the record that names it", async () => {
  const f = fixture(from.prompt);
  f.data.count = 0;
  f.data.items = [];
  await f.connect();
  await f.snapshot();
  f.data.items = [from];
  f.data.count = 1;
  await f.line.changed(parent.session);
  checkPeer(f.messages.find((m) => m["type"] === "event")?.["envelope"]);
});
test("a message that another session put into a running turn is not of the owner", async () => {
  const f = fixture(from.prompt);
  const added = { operation: from.prompt, text: from.text, state: "taken", from_session: from.from_session };
  f.data.items = [{ prompt: "mine", text: "Mine", state: { tag: "running" }, steers: [added] }];
  await f.connect();
  checkPeer(rows((await f.snapshot())[0]?.["events"])[0]);
});
test("a live addition of another session waits for the record that names it", async () => {
  const f = fixture(from.prompt);
  const mine = { prompt: "mine", text: "Mine", state: { tag: "running" } };
  f.data.count = 0;
  f.data.items = [mine];
  await f.connect();
  await f.snapshot();
  f.data.items = [{ ...mine, steers: [{ operation: from.prompt, text: from.text, state: "taken", from_session: from.from_session }] }];
  f.data.count = 1;
  await f.line.changed(parent.session);
  checkPeer(f.messages.find((m) => m["type"] === "event")?.["envelope"]);
});
test("an addition of the owner stays the owner's", async () => {
  const f = fixture("hint");
  f.data.items = [{ prompt: "mine", text: "Mine", state: { tag: "running" }, steers: [{ operation: "hint", text: "note", state: "taken" }] }];
  await f.connect();
  const update = obj(obj(rows((await f.snapshot())[0]?.["events"])[0])["update"]);
  expect(update["promptOrigin"]).toEqual({ actor: "human", source: "composer" });
});

const round = (id: string, more: Json = {}): Json =>
  ({ call: id, child: child.session, purpose: "review", state: "finished", approval_waiting: false, ...more });
async function continued(read: (body: Json) => Response) {
  const asked: Json[] = [];
  const data = { call: { ...call, id: "c-second", state: "open" }, at: 9 };
  const line = new Matrix(new Service(async (path, init) => {
    const body = obj(JSON.parse(typeof init.body === "string" ? init.body : ""));
    if (path === "/v1/commands") {
      const sessions = [{ ...parent, calls: true }, { ...child, call: data.call, changed_ms: data.at }];
      return body["tag"] === "list" ? Response.json({ tag: "listing", sessions })
        : Response.json({ tag: "record", summary: sessions.find((s) => s.session === body["session"]), items: [
          { prompt: "p-person", text: "Later", state: { tag: "delivered", reply: "A later answer" } },
        ] });
    }
    if (path !== "/v1/reviews/read") throw new Error("Unexpected path " + path);
    expect(new Headers(init.headers).get("matrix-reads")?.split(",")).toContain("call_rounds");
    asked.push(body);
    return read(body);
  }));
  await line.connect(() => undefined);
  const list = async () => rows(obj(await (await line.calls({ session: parent.session })).json())["calls"]);
  const one = async (id: string) => await line.calls({ session: parent.session, call: id });
  return { asked, data, line, list, one };
}

test("every round of a continued call keeps its own row, state, times and answer", async () => {
  const f = await continued((body) => body["result"] === undefined
    ? Response.json({ calls: [round("c-second", { state: "open", created_ms: 7 }), round("c-first", { state: "failed", created_ms: 3, ended_ms: 5 }), round("c-zero", { created_ms: 1, ended_ms: 2 })] })
    : Response.json({ text: "The answer of " + String(obj(body["result"])["call"]), state: "finished" }));
  const list = await f.list();
  expect(list.map((row) => [row["call_id"], row["child_session_id"], row["state"]])).toEqual([
    ["c-first", "n-child", "failed"], ["c-second", "n-child", "running"], ["c-zero", "n-child", "completed"],
  ]);
  expect(list[0]).toMatchObject({ created_at_ms: 3, updated_at_ms: 5, has_result: false, labels: { title: "Child" } });
  // They have ended: nothing is read again until there is another call.
  await f.list();
  expect(f.asked).toHaveLength(1);
  const answer = obj(obj(await (await f.one("c-zero")).json())["call"]);
  expect(answer["result"]).toEqual({ text: "The answer of c-zero" });
  expect(obj(obj(await (await f.one("c-first")).json())["call"])["result"]).toBeNull();
  expect((await f.one("c-nobody")).status).toBe(404);
});

test("a service from before names the rounds of reviews in pages without times", async () => {
  const f = await continued((body) => Response.json(body["before"] === undefined
    ? { calls: [round("c-second", { state: "open" })], next: 4 }
    : { calls: [round("c-first"), round("c-other", { child: "n-gone" })] }));
  expect((await f.list()).map((row) => [row["call_id"], row["created_at_ms"]])).toEqual([["c-second", 1], ["c-first", 1]]);
  expect(f.asked).toEqual([{ session: "n-parent" }, { session: "n-parent", before: 4 }]);
});

test("a lost read of the rounds keeps the last calls and is made again, a refused one is not", async () => {
  let status = 503;
  const f = await continued(() => status === 200
    ? Response.json({ calls: [round("c-first")] }) : Response.json({ reason: "no" }, { status }));
  expect((await f.list()).map((row) => row["call_id"])).toEqual(["c-second"]);
  status = 200;
  expect((await f.list()).map((row) => row["call_id"])).toEqual(["c-second", "c-first"]);
  const none = await continued(() => Response.json({ reason: "no" }, { status: 404 }));
  await none.list();
  expect((await none.list()).map((row) => row["call_id"])).toEqual(["c-second"]);
  expect(none.asked).toHaveLength(1);
});
