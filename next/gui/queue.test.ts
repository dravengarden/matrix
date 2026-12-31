import { expect, test } from "bun:test";
import { decodeDraftMark, Refusal, record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { inspect } from "./paths.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const session = "n-queue";
const summary = {
  title: "queue",
  created_ms: 1,
  changed_ms: 2,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 3,
  last: 0,
  session,
  provider: "codex",
  start: { tag: "ready" },
};
const waiting = (prompt: string, extra: Json = {}): Json => ({
  prompt,
  text: `text ${prompt}`,
  state: { tag: "waiting", reason: { tag: "queued" } },
  ...extra,
});
type Reply = (body: Json) => Response | Promise<Response>;
function open(items: readonly Json[], queue: Json | undefined, change: Reply, offers: Json = {}, busyMs = 300, sendingMs?: number) {
  const sent: Json[] = [];
  const messages: Json[] = [];
  const history = { tag: "record", summary, items, ...(queue === undefined ? {} : { queue }) };
  const line = new Matrix(
    new Service(async (path, init) => {
      const body: unknown = JSON.parse(typeof init.body === "string" ? init.body : "{}");
      if (!record(body)) throw new Error("expected object");
      if (path === "/v1/transcript") return Response.json({ events: [], first: 0, last: 0 });
      if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [summary] });
      if (body["tag"] === "history") return Response.json(history);
      sent.push(body);
      return change(body);
    }), undefined, 1000, busyMs, undefined, sendingMs,
  );
  const ready = line.connect((m) => messages.push(m), offers).then(() => line.changed(session));
  return { line, sent, messages, ready, history };
}
const accept: Reply = (body) =>
  Response.json({ tag: "accepted", session, operation: body["operation"] });
const three = [waiting("a"), waiting("b"), waiting("c")];

test("the row offers the running order and names texts that stay", async () => {
  const origin = { call: "o-1", child: "n-child" };
  const items = [waiting("a", { origin }), waiting("b"), waiting("c")];
  const { messages, ready } = open(items, { prompts: ["c", "a"] }, accept);
  await ready;
  const updated = messages.find((m) => m["type"] === "session_updated");
  expect(JSON.stringify(updated)).toContain('"next_queue":{"prompts":["c","a"],"fixed":["a"]}');
  const patch = messages.findLast((m) => m["type"] === "sync_patch");
  // "b" has left the editable queue: it is on its way and stands first.
  expect(JSON.stringify(patch).match(/text [abc]/g)).toEqual(["text b", "text c", "text a"]);
});

test("without a queue from the service nothing is offered and nothing is sent", async () => {
  const { line, messages, sent, ready } = open(three, undefined, accept);
  await ready;
  expect(JSON.stringify(messages)).not.toContain("next_queue");
  const result = await line.edit(session, { kind: "withdraw", prompt: "a" });
  expect(result.state).toBe("refused");
  expect(sent).toEqual([]);
});

test("each change is one command with its own operation", async () => {
  const { line, sent, ready } = open(three, { prompts: ["a", "b", "c"] }, accept);
  await ready;
  for (const edit of [
    { kind: "replace", prompt: "a", text: "new words" },
    { kind: "reorder", expected: ["a", "b", "c"], prompts: ["b", "a", "c"] },
    { kind: "withdraw", prompt: "c" },
  ] as const)
    expect(await line.edit(session, edit)).toEqual({ state: "done" });
  expect(sent.map((body): Json => ({ ...body, operation: "" }))).toEqual([
    { tag: "replace", operation: "", session, prompt: "a", text: "new words" },
    { tag: "reorder", operation: "", session, expected: ["a", "b", "c"], prompts: ["b", "a", "c"] },
    { tag: "withdraw", operation: "", session, prompt: "c" },
  ]);
  expect(new Set(sent.map((body) => body["operation"])).size).toBe(3);
});

test("a text that cannot be stored never leaves the page", async () => {
  const { line, sent, ready } = open(three, { prompts: ["a"] }, accept);
  await ready;
  for (const [prompt, text] of [
    ["a", "  "],
    ["a", "x".repeat(8193)],
    ["b", "already sent"],
  ] as const)
    expect((await line.edit(session, { kind: "replace", prompt, text })).state).toBe("refused");
  expect(sent).toEqual([]);
});

test("a refusal is final, a lost answer is only looked up", async () => {
  const refusal = open(three, { prompts: ["a"] }, () =>
    Response.json(
      { tag: "error", field: "prompt", rule: "not accepted: prompt already dispatched", value: "a" },
      { status: 409 },
    ),
  );
  await refusal.ready;
  expect(await refusal.line.edit(session, { kind: "withdraw", prompt: "a" })).toEqual({
    state: "refused",
    reason: "This message is already on its way. Nothing was changed.",
  });

  let found = false;
  const lost = open(three, { prompts: ["a"] }, (body) =>
    body["tag"] === "lookup" && found
      ? Response.json({
          tag: "lookup_result",
          operation: body["operation"],
          record: { tag: "record", summary, items: three },
        })
      : new Response(null, { status: 502 }),
  );
  await lost.ready;
  const first = await lost.line.edit(session, { kind: "replace", prompt: "a", text: "new" });
  expect(first.state).toBe("unclear");
  const operation = first.operation ?? "";
  expect((await lost.line.edit(session, { kind: "check", operation })).state).toBe("unclear");
  found = true;
  expect(await lost.line.edit(session, { kind: "check", operation })).toEqual({ state: "done" });
  expect(lost.sent.map((body) => [body["tag"], body["operation"]])).toEqual([
    ["replace", operation],
    ["lookup", operation],
    ["lookup", operation],
  ]);
});

test("pause, clear and send now are one command each", async () => {
  const stored: Reply = (body) =>
    body["tag"] === "pause"
      ? Response.json({ tag: "stored", session, operation: body["operation"] })
      : accept(body);
  const { line, sent, messages, ready, history } = open(three, { prompts: ["a", "b"] }, stored, { queue_control: true });
  await ready;
  for (const edit of [
    { kind: "send_now", prompt: "b" },
    { kind: "clear", expected: ["a", "b"] },
    { kind: "pause", paused: false },
  ] as const)
    expect(await line.edit(session, edit)).toEqual({ state: "done" });
  history.summary = { ...summary, paused: true } as typeof summary;
  // Send and pause waits until the row itself says so.
  await line.receive({ type: "set_paused", session_id: session, paused: true });
  expect(messages.findLast((m) => m["type"] === "session_updated")).toMatchObject({
    session: { paused: true },
  });
  expect(sent.map((body): Json => ({ ...body, operation: "" }))).toEqual([
    { tag: "send_now", operation: "", session, prompt: "b" },
    { tag: "clear", operation: "", session, expected: ["a", "b"] },
    { tag: "pause", operation: "", session, paused: false },
    { tag: "pause", operation: "", session, paused: true },
  ]);
  // Of what has already left the queue nothing is asked at all.
  expect((await line.edit(session, { kind: "clear", expected: ["c"] })).state).toBe("refused");
  expect(sent).toHaveLength(4);
});

test("a prompt which goes first says so, one which cuts a turn stays refused", async () => {
  const { line, sent, messages, ready } = open(three, { prompts: ["a"] }, accept, { send_first: true });
  await ready;
  const submit = { type: "submit", session_id: session, text: "words", content: [] };
  await line.receive({ ...submit, cmid: "x", front: true });
  await line.receive({ ...submit, cmid: "y", force: true });
  expect(sent).toEqual([{ tag: "prompt", operation: "x", session, text: "words", front: true }]);
  expect(messages.findLast((m) => m["type"] === "command_result")).toMatchObject({
    cmid: "y",
    outcome: "rejected",
  });
});

const kept = (prompt: string, extra: Json = {}): Json => ({
  ...waiting(prompt, extra),
  state: { tag: "kept", reason: "Removed." },
});
test("drafts are read once per change and stay apart from kept texts", async () => {
  const messages: Json[] = [];
  const sent: Json[] = [];
  let changes = 3;
  const line = new Matrix(
    new Service(async (path, init) => {
      const body: unknown = JSON.parse(typeof init.body === "string" ? init.body : "{}");
      if (!record(body)) throw new Error("expected object");
      if (path === "/v1/transcript") return Response.json({ events: [], first: 0, last: 0 });
      const row = { ...summary, drafts: changes };
      if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [row] });
      if (body["tag"] === "history") {
        const items = [kept("a"), kept("b", { moved: true })];
        return Response.json({ tag: "record", summary: row, items, queue: { prompts: [] } });
      }
      sent.push(body);
      if (body["tag"] !== "drafts")
        return Response.json({
          tag: body["tag"] === "prompt" ? "accepted" : "stored",
          session,
          operation: body["operation"],
        });
      return body["after"] === undefined
        ? Response.json({
            tag: "drafts",
            session,
            items: [{ id: "b", revision: 1, text: "text b" }],
            next: { position: 4 },
          })
        : Response.json({ tag: "drafts", session, items: [{ id: "d", revision: 2, text: "d" }] });
    }),
  );
  await line.connect((m) => messages.push(m), { drafts: true });
  await line.changed(session);
  await line.changed(session);
  expect(sent).toHaveLength(2);
  expect(messages.findLast((m) => m["type"] === "sync_patch")?.["value"]).toMatchObject({
    drafts: [
      { id: "a", kept_reason: "Removed." },
      { id: "b", revision: 1 },
      { id: "d", revision: 2, text: "d" },
    ],
  });
  sent.length = 0;
  const path = "https://local/api/sessions/n-queue/draft-copies/d";
  expect(await inspect(new Request(path, {method:"DELETE"}))).toBe("new");
  expect(await inspect(new Request(path, {method:"POST"}))).toBe("refused");
  for (const body of [{text:"old",content:[]}, {text:"d",content:[{type:"image"}]}])
    expect((await line.undoCopy(session, "d", body)).status).toBe(409);
  expect(sent).toHaveLength(0);
  expect((await line.undoCopy(session, "d", {text:"d", content:[{type:"text", text:"d"}]})).status).toBe(204);
  expect(sent).toMatchObject([{tag:"drop_draft", session, draft:{id:"d", revision:2}}]);
  sent.length = 0;
  const draft = decodeDraftMark({ id: "d", revision: 2 });
  const older = decodeDraftMark({ id: "d", revision: 1 });
  if (draft instanceof Refusal || older instanceof Refusal) throw new Error("fixture");
  for (const edit of [
    { kind: "save_draft", draft, text: "new" },
    { kind: "drop_draft", draft },
    { kind: "send_draft", draft, text: "go", front: true },
  ] as const)
    expect(await line.edit(session, edit)).toEqual({ state: "done" });
  expect(
    (await line.edit(session, { kind: "drop_draft", draft: older })).state,
  ).toBe("refused");
  expect(sent.map((body): Json => ({ ...body, operation: "" }))).toEqual([
    { operation: "", session, draft, text: "new", tag: "save_draft" },
    { operation: "", session, tag: "drop_draft", draft },
    { operation: "", session, draft, text: "go", front: true, tag: "prompt" },
  ]);
  sent.length = 0;
  for (const message of [
    { type: "edit_draft", cmid: "one", text: "new", content: [{ type: "text", text: "new" }] },
    { type: "remove_draft", cmid: "two" },
    { type: "activate_draft", cmid: "three" },
  ]) await line.receive({ ...message, session_id: session, id: "d" });
  expect(sent).toEqual([
    { operation: "one", session, draft, text: "new", tag: "save_draft" },
    { operation: "two", session, draft, tag: "drop_draft" },
    { operation: "three", session, draft, text: "d", tag: "prompt" },
  ]);
  // The outbox may repeat a new draft: the operation is the same one.
  sent.length = 0;
  changes = 4;
  const add = { type: "add_draft", session_id: session, cmid: "new", text: "x", content: [] };
  await line.receive(add);
  await line.receive(add);
  const saves = sent.filter((body) => body["tag"] === "save_draft");
  expect(saves).toEqual([
    { tag: "save_draft", operation: "new", session, text: "x" },
    { tag: "save_draft", operation: "new", session, text: "x" },
  ]);
  expect(messages.findLast((m) => m["type"] === "sync_patch")?.["confirmed"]).toEqual(["new"]);
  await line.receive({ ...add, cmid: "lost", kept_reason: "Not confirmed" });
  expect(sent.filter((body) => body["tag"] === "save_draft")).toHaveLength(2);
});

test("move_draft uses the displayed revision and refreshes both queues", async () => {
  const calls: Json[] = [];
  const loaded: unknown[] = [];
  const line = new Matrix(new Service(async (path, init) => {
    const body: unknown = JSON.parse(String(init.body));
    if (!record(body)) throw new Error("object");
    if (path === "/v1/drafts/move") {
      calls.push(body);
      return Response.json(body);
    }
    if (path === "/v1/transcript") return Response.json({ events: [], first: 0, last: 0 });
    if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [summary] });
    const id = body["session"];
    if (body["tag"] === "history") {
      loaded.push(id);
      return Response.json({ tag: "record", summary: { ...summary, session: id, drafts: 1 }, items: [] });
    }
    return Response.json({ tag: "drafts", session: id, items: [{ id: "d", revision: 7, text: "body" }] });
  }));
  const move = { type: "move_draft", session_id: session, id: "d", to_session: "n-main" };
  await line.connect(() => {}, { drafts: true });
  await line.changed(session);
  await line.receive(move);
  expect(calls).toHaveLength(0);
  await line.connect(() => {}, { drafts: true, move_draft: true });
  await line.changed(session);
  loaded.length = 0;
  await line.receive(move);
  expect(calls).toHaveLength(1);
  expect(calls[0]).toMatchObject({ session, to_session: "n-main", draft: { id: "d", revision: 7 } });
  expect(loaded).toContain(session);
  expect(loaded).toContain("n-main");
});

test("a scheduled draft has its own offer and confirms the original operation", async () => {
  const sent: Json[] = [];
  const messages: Json[] = [];
  const line = new Matrix(new Service(async (path, init) => {
    const body: unknown = JSON.parse(String(init.body));
    if (!record(body)) throw new Error("object");
    if (path === "/v1/drafts/time") {
      sent.push(body);
      return Response.json({ tag: "stored", operation: body["operation"], session });
    }
    if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [summary] });
    if (body["tag"] === "history") return Response.json({ tag: "record", summary: { ...summary, drafts: 1 }, items: [] });
    return Response.json({ tag: "drafts", session, items: [{ id: "d", revision: 1, text: "body", schedule }] });
  }));
  const schedule = { fire_at_ms: 1234567890000, delivery: "front" };
  const create = { type: "schedule_draft", session_id: session, cmid: "d", text: "body", ...schedule };
  await line.connect(() => {}, { drafts: true });
  await line.receive(create);
  expect(sent).toHaveLength(0);
  await line.connect((m) => messages.push(m), { drafts: true, schedule_draft: true });
  await line.receive(create);
  expect(sent).toEqual([{ session, operation: "d", text: "body", schedule }]);
  expect(messages.at(-1)).toMatchObject({ confirmed: ["d"], value: { drafts: [{ schedule }] } });
  await line.receive({ type: "unschedule_draft", session_id: session, id: "d" });
  expect(sent[1]).toMatchObject({ session, draft: { id: "d", revision: 1 } });
});

test("wrap-up requires a front prompt and the exact delivery target", async () => {
  const { line, sent, ready } = open(three, { prompts: ["a"] }, accept, { send_first: true });
  await ready;
  const submit = { type: "submit", session_id: session, text: "words", content: [], wrap_up: true };
  const wrap = {worker_epoch:"w",turn_id:"a"};
  await line.receive({ ...submit, cmid: "x", front: true });
  await line.receive({ ...submit, cmid: "y", wrap_up_target: wrap });
  await line.receive({ ...submit, cmid: "z", front: true, wrap_up_target: wrap });
  expect(sent).toEqual([{ tag: "prompt", operation: "z", session, text: "words", front: true, wrap }]);
});

test("old queue commands retain the outbox operation, order and target", async () => {
  const { line, sent, messages, ready } = open(three, { prompts: ["a", "b", "c"] }, accept, {
    queue_control: true, send_first: true, drafts: true,
  });
  await ready;
  for (const message of [
    { type: "edit_queued", id: "a", text: "fixed", content: [], cmid: "c-edit" },
    { type: "remove_queued", id: "b", cmid: "c-drop" },
    { type: "request_send_queued", id: "c", cmid: "c-now" },
    { type: "reorder_queue", order: ["c", "a", "b"] },
    { type: "queued_to_draft", id: "a" },
    { type: "clear_queue" },
  ]) await line.receive({ session_id: session, ...message });
  expect(sent.map((body) => body["tag"])).toEqual(["replace", "withdraw", "send_now", "reorder", "withdraw", "clear"]);
  expect(sent[0]).toEqual({ tag: "replace", session, operation: "c-edit", prompt: "a", text: "fixed" });
  expect(sent[3]).toMatchObject({ expected: ["a", "b", "c"], prompts: ["c", "a", "b"] });
  expect(sent[4]).toMatchObject({ prompt: "a", to_draft: true });
  expect(sent[5]).toMatchObject({ expected: ["a", "b", "c"] });
  for (const cmid of ["c-edit", "c-drop", "c-now"])
    expect(messages.some((m) => m["state"] === "queue:" + session && JSON.stringify(m["confirmed"]) === JSON.stringify([cmid]))).toBe(true);
});

test("a cut followed by replay only looks up the queue mutation", async () => {
  const { line, sent, ready, messages } = open(three, { prompts: ["a"] }, (body) =>
    body["tag"] === "lookup" ? Response.json({
      tag: "lookup_result", operation: "c-1", record: { tag: "record", summary, items: three },
    }) : new Response(null, { status: 502 }), { queue_control: true });
  await ready;
  const remove = { type: "remove_queued", session_id: session, id: "a", cmid: "c-1" };
  await line.receive(remove);
  await line.receive(remove);
  expect(sent.map((m) => [m["tag"], m["operation"]])).toEqual([["withdraw", "c-1"], ["lookup", "c-1"]]);
  expect(messages.at(-1)).toMatchObject({ confirmed: ["c-1"] });
});

test("queue commands cannot drop attachments, target call rows or invent offers", async () => {
  const items = [waiting("a", { origin: { call: "o-1", child: "n-child" } }), waiting("b")];
  const { line, sent, messages, ready } = open(items, { prompts: ["a","b"] }, accept, {});
  await ready;
  for (const message of [
    { type: "request_send_queued", id: "b" },
    { type: "remove_queued", id: "a" },
    { type: "remove_queued", id: "gone" },
    { type: "edit_queued", id: "b", text: "changed", content: [{type:"image"}] },
    { type: "force_push_queued", id: "b" },
  ]) {
    await line.receive({ session_id: session, cmid: "c-" + messages.length, ...message });
    expect(messages.at(-1)).toMatchObject({ type: "command_result", outcome: "rejected" });
  }
  expect(sent).toEqual([]);
});

test("a refused lookup is not proof that the queue operation failed", async () => {
  const { line, ready } = open(three, { prompts: ["a"] }, () =>
    Response.json({ tag: "not_accepted", reason: "not accepted: busy" }, { status: 409 }));
  await ready;
  expect((await line.edit(session, { kind: "check", operation: "edit" })).state).toBe("unclear");
});

test("edit_draft stores the visible revision only after every attachment has a receipt", async () => {
  const sent: Json[] = [];
  const row = { ...summary, drafts: 1 };
  let blocked = 0;
  const line = new Matrix(new Service(async (path, init) => {
    if (path.startsWith("/v1/uploads/") && blocked) return new Response("private", { status: blocked });
    if (path.startsWith("/v1/uploads/")) return Response.json({
      digest: path.split("/").at(-1), media: "text/plain", bytes: 3,
    });
    const body: unknown = JSON.parse(typeof init.body === "string" ? init.body : "{}");
    if (!record(body)) throw new Error("fixture");
    switch (body["tag"]) {
      case "list": return Response.json({ tag: "listing", sessions: [row] });
      case "history": return Response.json({ tag: "record", summary: row, items: [] });
      case "drafts": return Response.json({ tag: "drafts", session, items: [{ id: "d", revision: 3, text: "old" }] });
      case "save_draft":
        sent.push(body);
        return Response.json({ tag: "stored", session, operation: body["operation"] });
      default: return Response.json({ events: [], first: 0, last: 0 });
    }
  }));
  const message = { type: "edit_draft", id: "d", cmid: "edit", text: "new", session_id: session,
    content: [{ type: "resource", resource: { uri: "attachment:///one.txt", mimeType: "text/plain", text: "one" } }] };
  const messages: Json[] = [];
  await line.connect(m => messages.push(m), { drafts: true, uploads: true });
  await line.changed(session);
  for (const [code, why] of [[403, "Attachment upload denied."], [413, "Attachment too large."],
    [429, "Too many uploads. Try again later."], [503, "Attachment upload not confirmed."]] as const) {
    blocked = code;
    await line.receive(message);
    expect(messages.at(-1)).toEqual({ type: "error", session_id: session, message: why + " Check Drafts before trying again." });
    expect(sent).toEqual([]);
  }
  blocked = 0;
  for (const uploads of [false, true]) {
    await line.connect(() => {}, { drafts: true, uploads });
    await line.changed(session);
    await line.receive(message);
    expect(sent.length).toBe(Number(uploads));
  }
  expect(sent[0]).toMatchObject({ draft: { id: "d", revision: 3 }, operation: "edit", text: "new",
    content: [{ name: "one.txt", type: "file" }] });
});

test("a session in Trash refuses every new text with one clear sentence and keeps it on the page", async () => {
  const rule = "not accepted: this session is in Trash, restore it first";
  const said = "This session is in Trash. Restore it to continue.";
  const messages: Json[] = [];
  let row: Json = { ...summary, drafts: 1 };
  const line = new Matrix(new Service(async (path, init) => {
    if (path.startsWith("/v1/uploads/") || path.startsWith("/v1/drafts/")) return new Response(rule, { status: 409 });
    const body: unknown = JSON.parse(typeof init.body === "string" ? init.body : "{}");
    if (!record(body)) throw new Error("fixture");
    switch (body["tag"]) {
      case "list": return Response.json({ tag: "listing", sessions: [row] });
      case "history": return Response.json({ tag: "record", summary: { ...row, session: body["session"] }, items: [] });
      case "lookup": return new Response(null, { status: 503 });
      case "drafts": return Response.json({ tag: "drafts", session: body["session"], items: ["d", "e"].map((id) => ({ id, revision: 1, text: id })) });
      case "prompt":
      case "save_draft": return Response.json({ tag: "error", field: "operation", rule, value: "" }, { status: 422 });
      default: return Response.json({ events: [], first: 0, last: 0 });
    }
  }));
  await line.connect((message) => { messages.push(message); },
    { drafts: true, uploads: true, draft_order: true, move_draft: true, schedule_draft: true });
  await line.changed(session);
  const picture = [{ type: "resource", resource: { uri: "attachment:///one.txt", mimeType: "text/plain", text: "one" } }];
  // Moved on another device: this page has not heard of it yet.
  for (const message of [
    { type: "add_draft", text: "kept" },
    { type: "edit_draft", id: "d", text: "kept", content: [] },
    { type: "submit", text: "kept" },
    { type: "schedule_draft", text: "kept", fire_at_ms: 5 },
  ]) {
    const cmid = "c-" + message.type;
    messages.length = 0;
    await line.receive({ ...message, cmid, session_id: session });
    expect(messages).toContainEqual({ type: "command_result", session_id: session, cmid, outcome: "rejected", message: said });
  }
  messages.length = 0;
  await line.receive({ type: "reorder_drafts", session_id: session, order: ["e", "d"] });
  expect(messages).toContainEqual({ type: "error", session_id: session, message: said });
  await line.receive({ type: "move_draft", session_id: session, id: "d", to_session: "n-other" });
  expect(messages.at(-1)?.["message"]).toBe("One of these sessions is in Trash. Restore it to move the draft.");
  // It heard of it, and the attachment is refused first.
  row = { ...row, trashed_ms: 5 };
  await line.changed(session);
  for (const type of ["add_draft", "submit"]) {
    messages.length = 0;
    await line.receive({ type, cmid: "c-file", session_id: session, text: "kept", content: picture });
    expect(messages).toContainEqual({ type: "command_result", session_id: session, cmid: "c-file", outcome: "rejected", message: said });
  }
});

test("missing offers and malformed pause frames never promote or release waiting prompts", async () => {
  for (const offers of [{}, { queue_control: true }]) {
    const { line, sent, ready } = open(three, { prompts: ["a"] }, accept, offers);
    await ready;
    await line.receive({ type: "submit", session_id: session, cmid: "c-first", text: "one", front: true });
    await line.receive({ type: "set_paused", session_id: session });
    if (!offers.queue_control) await line.receive({ type: "set_paused", session_id: session, paused: false });
    expect(sent).toEqual([]);
  }
});

test("a held account cannot send or promote from the original page", async () => {
  const { line, sent, ready, history, messages } = open(three, { prompts: ["a"] }, accept, { queue_control: true });
  await ready;
  history.summary = { ...summary, holds: ["suspended"] } as typeof summary;
  await line.changed(session);
  await line.receive({ type: "submit", session_id: session, cmid: "c-held", text: "one" });
  await line.receive({ type: "request_send_queued", session_id: session, cmid: "c-now", id: "a" });
  expect(sent).toEqual([]);
  expect(messages.filter(m => m["outcome"] === "rejected")).toHaveLength(2);
});

for (const same of [false,true]) test("a competing draft reorder refreshes the winning order without sending text, same order "+same, async () => {
  let changes=2;
  const messages:Json[]=[];
  const writes:Json[]=[];
  const line=new Matrix(new Service(async(path,init)=>{
    const body: unknown = JSON.parse(typeof init.body === "string" ? init.body : "{}");
    if (!record(body)) throw new Error("body");
    const row={...summary,drafts:changes};
    if(body["tag"]==="list")return Response.json({tag:"listing",sessions:[row]});
    if(body["tag"]==="history")return Response.json({tag:"record",summary:row,items:[]});
    if(body["tag"]==="drafts"){
      expect(body["expected"]).toBe(changes);
      const order=changes===2||!same?["a","b"]:["b","a"];
      return Response.json({tag:"drafts",session,items:order.map(id=>({id,text:id,revision:1}))});
    }
    writes.push(body);
    expect(path).toBe("/v1/drafts/order");
    changes++;
    return new Response(null,{status:409});
  }));
  const msg={type:"reorder_drafts",session_id:session,order:["b","a"]};
  await line.connect(m=>messages.push(m),{drafts:true,draft_order:true});
  await line.changed(session);
  await line.receive({...msg,order:["a","a"]});
  expect(writes).toHaveLength(0);
  messages.length = 0;
  await line.receive(msg);
  expect(writes).toEqual([{session,expected:2,order:["b","a"]}]);
  expect(messages.findLast(m=>m["type"]==="sync_patch")?.["value"]).toMatchObject({drafts:same?[{id:"b"},{id:"a"}]:[{id:"a"},{id:"b"}]});
  expect(messages.some(m=>m["type"]==="error")).toBe(!same);
});


test("a lost draft order reply is unconfirmed and never resubmitted", async () => {
  let writes = 0;
  const service = new Service(async () => {
    writes++;
    throw new Error("connection lost after commit");
  });
  const result = await service.reorderDrafts({ session, expected: 2, order: ["b", "a"] });
  expect(result).toBe("unknown");
  expect(writes).toBe(1);
});

for (const later of ["accepted", "missing", "cut"]) {
  test("a negative legacy queue lookup never releases the number: " + later, async () => {
    const missing = () => Response.json(
      { tag: "error", field: "operation", value: "", rule: "never accepted" }, { status: 409 },
    );
    let checks = 0;
    const { line, sent, ready } = open(three, { prompts: ["a"] }, () => {
      if (++checks === 1 || later === "missing") return missing();
      if (later === "cut") throw new Error("cut");
      return Response.json({
        tag: "lookup_result", operation: "edit", record: { tag: "record", summary, items: three },
      });
    });
    await ready;
    const check = () => line.edit(session, {kind:"check",operation:"edit"});
    expect((await check()).state).toBe("unclear");
    expect((await check()).state).toBe(later === "accepted" ? "done" : "unclear");
    expect(sent.map(row => [row["tag"], row["operation"]])).toEqual([["lookup", "edit"], ["lookup", "edit"]]);
  });
}

for (const loss of ["replace", "history", "wrong receipt"]) {
  test("lease release after queued edit with lost " + loss, async () => {
    const messages: Json[] = [];
    const writes: Json[] = [];
    let editing: unknown;
    let item = waiting("a");
    let cuts = loss === "history" ? 2 : 0;
    const line = new Matrix(new Service(async (path, init) => {
      const q: unknown = JSON.parse(String(init.body));
      if (!record(q)) throw new Error("expected command");
      if (path === "/v1/queue/lease") {
        editing = q["action"] === "release" ? undefined : q["editing"];
        return new Response(null, { status: 204 });
      }
      const page = { tag: "record", summary, items: [item], queue: { prompts: ["a"], editing } };
      switch (q["tag"]) {
        case "list": return Response.json({ tag: "listing", sessions: [summary] });
        case "history":
          if (cuts > 0 && writes.length) {
            cuts--;
            return new Response(null, { status: 502 });
          }
          return Response.json(page);
        case "replace":
          writes.push(q);
          item = waiting("a", { text: q["text"] });
          return loss === "history" ? accept(q) : new Response(null, { status: 502 });
        case "lookup":
          writes.push(q);
          return Response.json({
            tag: "lookup_result", operation: loss === "wrong receipt" ? "other" : q["operation"], record: page,
          });
        default: throw new Error("unexpected command");
      }
    }));
    const lease = { type: "set_queue_editing", session_id: session, id: "a", token: "mine" };
    await line.connect((event) => messages.push(event), { queue_lease: true });
    try {
      await line.receive(lease);
      await Promise.all([
        line.receive({ type: "edit_queued", session_id: session, id: "a", text: "saved",
          content: [{ type: "text", text: "saved" }], cmid: "edit-one" }),
        line.receive({ ...lease, id: null }),
      ]);
      const patches = messages.filter((m) => m["state"] === "queue:" + session);
      const receipts = patches.filter((m) => JSON.stringify(m["confirmed"]) === '["edit-one"]');
      expect(receipts).toHaveLength(loss === "wrong receipt" ? 0 : 1);
      if (receipts.length) expect(receipts[0]).toMatchObject({ value: { queue: [{ id: "a", text: "saved" }] } });
      expect(patches.at(-1)).toMatchObject({ value: { editing: null, queue: [{ id: "a", text: "saved" }] } });
      expect(writes.map((q) => [q["tag"], q["operation"]])).toEqual([
        ["replace", "edit-one"], ...(loss === "history" ? [] : [["lookup", "edit-one"]]),
      ]);
    } finally {
      line.close();
    }
  });
}

test("a restored draft says its scheduled time passed in Trash", async () => {
  const messages: Json[] = [];
  const schedule = { fire_at_ms: 1234567890000, delivery: "front" };
  const line = new Matrix(new Service(async (path, init) => {
    if (path === "/v1/transcript") return Response.json({ events: [], first: 0, last: 0 });
    const q: unknown = JSON.parse(String(init.body));
    if (!record(q)) throw new Error("object");
    if (q["tag"] === "list") return Response.json({ tag: "listing", sessions: [summary] });
    if (q["tag"] === "history") return Response.json({ tag: "record", summary: { ...summary, drafts: 2 }, items: [] });
    return Response.json({ tag: "drafts", session, items: [
      { id: "d", revision: 2, text: "body", schedule, missed_in_trash: true },
    ] });
  }));
  await line.connect(m => messages.push(m), { drafts: true });
  const bootstrap = await line.bootstrap(session);
  expect(bootstrap).toMatchObject({ messages: expect.arrayContaining([
    { type: "error", message: "Scheduled draft not sent. Its time passed in Trash. Check Drafts." },
  ]) });
  const next = await line.bootstrap(session);
  expect(JSON.stringify(next)).not.toContain("not sent");
  expect(messages.filter(m => m["type"] === "error")).toEqual([]);
});

test("an older stopped queue shows Resume and waits for the person", async () => {
  const queue = { prompts: ["a", "b", "c"] };
  const { line, sent, messages, ready, history } = open(three, queue, accept, { queue_control: true });
  Object.assign(history, { stopped_queue: queue });
  await ready;
  expect(sent).toHaveLength(0);
  expect(messages.findLast(m => m["type"] === "session_updated")).toMatchObject({
    session: { paused: true },
  });
  await line.receive({ type: "set_paused", session_id: session, paused: false });
  expect(sent.map(q => q["tag"])).toEqual(["resume"]);
  line.close();
});

test("only a definite busy refusal can retry Resume on the same stopped queue", async () => {
  for (const mode of ["busy", "changed", "unknown"]) {
    const queue = { prompts: ["a", "b", "c"] };
    const { line, sent, ready, history } = open(three, queue, (body) => {
      if (mode === "unknown") return new Response(null, { status: 500 });
      if (sent.length > 1) return accept(body);
      if (mode === "changed") Object.assign(history, { stopped_queue: { prompts: ["c"] } });
      return Response.json({ tag: "error", field: "session", value: session,
        rule: "not accepted: session busy, retry with the same operation ID" }, { status: 409 });
    }, { queue_control: true });
    Object.assign(history, { stopped_queue: queue });
    await ready;
    await line.receive({ type: "set_paused", session_id: session, paused: false });
    expect(sent.map(q => q["tag"])).toEqual(mode === "busy" ? ["resume", "resume"] :
      mode === "unknown" ? ["resume", "lookup"] : ["resume"]);
    expect(new Set(sent.map(q => q["operation"])).size).toBe(1);
    line.close();
  }
});

test("completed queue withdrawals leave no live wait but preserve drafts and other warnings",async()=>{
  const removed = "Removed from the queue by a person.";
  const moved = "Moved to drafts by a person.";
  const items = [
    {...kept("a"),state:{tag:"kept",reason:removed}},
    {...kept("b",{moved:true}),state:{tag:"kept",reason:moved}},
  ];
  const cases: Json[][] = [[],[kept("other")],[{...waiting("unknown"),state:{tag:"unknown",attempt_id:"attempt",link:"offline"}}]];
  for(const extra of cases) {
    const {messages,ready}=open([...items,...extra],{prompts:[]},accept);
    await ready;
    const latest=messages.findLast(m=>m["type"]==="session_updated")?.["session"];
    if(!record(latest)) throw new Error("missing update");
    const wait=latest["resource_wait"];
    if(!extra.length) expect(wait).toBeUndefined();
    else expect(wait).toBe(extra[0]?.["prompt"]==="other" ? "Removed." :
      "Delivery unconfirmed. Check before sending again. text unknown");
    expect(messages.findLast(m=>m["type"]==="sync_patch")?.["value"]).toMatchObject({
      drafts:expect.arrayContaining([expect.objectContaining({id:"a",kept_reason:removed})])
    });
  }
});

test("only the cleanup of a withdrawn history copy is stale", async () => {
  const removed = { ...kept("a"), state: { tag: "kept", reason: "Removed from the queue by a person." } };
  const dropped = { ...removed, prompt: "dropped", moved: false };
  const moved = { ...removed, prompt: "moved", moved: true };
  const { line, messages, ready, sent } = open([removed, dropped, moved, kept("b")], { prompts: [] }, accept, { drafts: true });
  await ready;
  for (const id of ["a", "dropped", "moved", "b", "missing"])
    await line.receive({ type: "remove_draft", id, cmid: id, session_id: session });
  expect(messages.filter(m => m["type"] === "command_result").map(m => [m["cmid"], m["outcome"]]))
    .toEqual([["a", "stale"], ["dropped", "stale"], ["moved", "rejected"], ["b", "rejected"], ["missing", "rejected"]]);
  expect(sent).toEqual([]);
});

test("refused attachment saves and recovery copies explain the offer and never confirm", async () => {
  const { line, messages, ready, sent } = open([], { prompts: [] }, accept, { drafts: true });
  await ready;
  messages.length = 0;
  for (const cmid of ["save", "save", "recovery-save"]) {
    await line.receive({ type: "add_draft", session_id: session, cmid, text: "keep", content: [
      { type: "text", text: "keep" },
      { type: "resource", resource: { uri: "attachment:///sample.txt", mimeType: "text/plain", text: "sample" } },
    ] });
    expect(messages.splice(0)).toMatchObject([
      { type: "command_result", outcome: "rejected", cmid, message: expect.stringContaining("uploads are off") },
      { type: "error", session_id: session, message: expect.stringContaining("uploads are off") },
    ]);
  }
  expect(sent).toEqual([]);
});

test("a denied upload cannot disprove a draft save whose response was lost", async () => {
  let saves = 0;
  const out: Json[] = [];
  const line = new Matrix(new Service(async (path, init) => {
    if (path.startsWith("/v1/uploads/")) return saves ? new Response(null, { status: 403 }) :
      Response.json({ digest: path.split("/").at(-1), bytes: 3, media: "text/plain" });
    const q: unknown = JSON.parse(String(init.body));
    if (!record(q)) throw new Error("fixture");
    if (q["tag"] === "list") return Response.json({ tag: "listing", sessions: [summary] });
    if (q["tag"] === "history") return Response.json({ tag: "record", summary, items: [] });
    if (q["tag"] === "save_draft") { saves++; throw new TypeError("lost response"); }
    return Response.json({ events: [], first: 0, last: 0 });
  }));
  await line.connect(m => out.push(m), { drafts: true, uploads: true });
  await line.changed(session);
  const save = { type: "add_draft", session_id: session, cmid: "same", text: "keep", content: [
    { type: "resource", resource: { uri: "attachment:///one.txt", mimeType: "text/plain", text: "one" } },
  ] };
  await line.receive(save);
  await line.receive(save);
  expect(saves).toBe(1);
  expect(out.at(-1)?.["message"]).toContain("Attachment upload denied. Check Drafts");
  expect(JSON.stringify(out)).not.toContain("was not saved");
});

test("manual Resume retries only a definite busy refusal on the same pause", async () => {
  for (const mode of ["busy", "limit", "changed", "worker", "last", "released", "unclear", "pause"]) {
    const { line, sent, ready, history, messages } = open(three, { prompts: ["a", "b", "c"] }, body => {
      if (mode === "unclear") return new Response(null, { status: 500 });
      if (mode === "busy" && sent.length === 2)
        return Response.json({ tag: "stored", session, operation: body["operation"] });
      if (mode === "changed") history.queue = { prompts: ["b", "c"] };
      if (mode === "worker") Object.assign(history.summary, { worker: { state: "available", attempt_id: "new" } });
      if (mode === "last") history.summary.last++;
      if (mode === "released") history.summary = summary;
      return Response.json({ tag: "error", field: "session", value: session,
        rule: "not accepted: session busy, retry with the same operation ID" }, { status: 409 });
    }, { queue_control: true }, 1);
    history.summary = { ...summary, paused: true } as typeof summary;
    await ready;
    await line.receive({ type: "set_paused", session_id: session, paused: mode === "pause" });
    if (mode === "limit") expect(JSON.stringify(messages)).toContain("The session is busy. Press Resume again.");
    expect(sent).toHaveLength(mode === "limit" ? 11 : mode === "busy" ? 2 : 1);
    expect(new Set(sent.map(q => q["operation"])).size).toBe(1);
    for (const q of sent) expect(q).toMatchObject({ tag: "pause", paused: mode === "pause", session });
    line.close();
  }
});

test("Resume from the initial list distinguishes a Stop before bootstrap", async () => {
  const tags: unknown[] = [];
  const queue = { prompts: ["a", "b", "c"] };
  const line = new Matrix(new Service(async (_, init) => {
    const command: unknown = JSON.parse(String(init.body));
    if (!record(command)) throw new Error("expected command");
    const tag = command["tag"];
    tags.push(tag);
    if (tag === "list") return Response.json({ tag: "listing", sessions: [{ ...summary, paused: true }] });
    if (tag === "history") return Response.json({ tag: "record", summary, items: three, queue, stopped_queue: queue });
    return accept(command);
  }));
  await line.connect(() => {}, { queue_control: true });
  expect(tags).toEqual(["list"]);
  await line.receive({ type: "set_paused", session_id: session, paused: false });
  expect(tags).toEqual(["list", "history", "resume", "history"]);
  line.close();
});

test("only a freshly dispatched prompt waits for worker evidence, for a bounded time", async () => {
  const items = [waiting("a")];
  const { line, ready, messages, sent } = open(items, undefined, accept, {}, 300, 120);
  const latest = () => {
    const row = messages.findLast(m => m["type"] === "session_updated")?.["session"];
    if (!record(row)) throw new Error("missing update");
    return row["resource_wait"];
  };
  await ready;
  items[0] = waiting("a", { state: { tag: "unknown", attempt_id: "new", link: "/sessions/" + session } });
  await line.changed(session);
  expect(latest()).toBeUndefined(); // the original outgoing row then shows Sending…
  await line.changed(session);
  await Bun.sleep(200);
  expect(latest()).toBe("Delivery unconfirmed. Check before sending again. text a");
  await line.changed(session);
  expect(latest()).toBe("Delivery unconfirmed. Check before sending again. text a");
  expect(sent).toEqual([]);
});

test("a local refusal identifies the actual problem and never posts", async () => {
  const { line, ready, messages, sent } = open([], undefined, accept, { uploads: true });
  await ready;
  const replies: string[] = [];
  line.recover = (_session, _id, detail, valid) => { if (valid()) replies.push(detail); };
  for (const [cmid, text] of [["lost", "![lost](matrix-att:gone)"], ["large", "界".repeat(100000)]]) {
    await line.receive({ type: "submit", session_id: session, cmid, text, content: [] });
  }
  expect(replies).toHaveLength(2);
  expect(replies[0]).toContain("attachment is missing");
  expect(replies[0]).not.toContain("256 KiB");
  expect(replies[1]).toContain("300000 bytes");
  expect(replies[1]).toContain("256 KiB");
  expect(messages.filter(m => m["type"] === "command_result")).toHaveLength(2);
  expect(sent).toEqual([]);
});

test("a waiting owner's message can surface delivery recovery, a call stays a call",async()=>{
  const {messages,ready}=open([waiting("own"),waiting("notice",{origin:{call:"o-1",child:"n-child"}})],
    {prompts:["own","notice"]},accept);
  await ready;
  expect(messages.findLast(m=>m["type"]==="sync_patch")?.["value"]).toMatchObject({
    queue:[{id:"own",cmid:"own",origin:{kind:"owner"}},{id:"notice",origin:{kind:"cowboy",source:"call"}}],
  });
});

test("Sending keeps its own ten seconds across delivery lookups", async () => {
  const { line, ready } = open([], undefined, accept);
  await ready;
  expect(line.settleMs).toBe(1000);
  expect(line.sendingMs).toBe(10_000);
  line.close();
});

test("a refusal after a prompt POST never restores the composer", async () => {
  const { line, ready, sent, messages } = open([], undefined, () =>
    Response.json({ tag: "error", field: "operation", value: "", rule: "operation closed" }, { status: 409 }));
  await ready;
  let restored = false;
  line.recover = () => { restored = true; };
  await line.receive({ type: "submit", session_id: session, cmid: "posted", text: "hello", content: [] });
  expect(sent.map(row => row["tag"])).toEqual(["prompt"]);
  expect(messages.some(m => m["type"] === "command_result" && m["outcome"] === "rejected")).toBe(true);
  expect(restored).toBe(false);
  line.close();
});

test("paid worker away returns the exact refused submit to composer recovery",async()=>{
  const {line,ready}=open([],undefined,()=>Response.json({tag:"error",field:"operation",rule:"not accepted: Machine or worker unavailable. Paid prompt not sent. Send when ready.",value:""},{status:409}));
  const returned:string[]=[];
  line.recover=(s,id,why,valid)=>{if(valid())returned.push(s,id,why)};
  await ready;
  await line.receive({type:"submit",session_id:session,cmid:"away",text:"keep me",content:[]});
  expect(returned.slice(0,2)).toEqual([session,"away"]);
});

test("idle model acknowledgement is quiet and cannot flash an unknown delivery on Send", async () => {
  const items = [waiting("a")];
  const { line, ready, messages, history } = open(items, undefined, accept, {}, 300, 120);
  await ready;
  const reason = "Waiting for the worker to confirm model and effort before the next prompt.";
  const update = async (queued: number) => {
    history.summary = {...summary,queued,...{issue:{state:"waiting",input_id:"options",reason}}};
    await line.changed(session);
    const row = messages.findLast(m => m["type"] === "session_updated")?.["session"];
    if (!record(row)) throw new Error("missing update");
    return row["resource_wait"];
  };
  expect(await update(1)).toBe(reason);
  items[0] = waiting("a", { state: { tag:"unknown",attempt_id:"new",link:"/sessions/"+session } });
  expect(await update(0)).toBeUndefined();
  await Bun.sleep(200);
  expect(await update(0)).toContain("Delivery unconfirmed");
  items.length = 0;
  expect(await update(0)).toBeUndefined();
  line.close();
});

test("a watch ahead of the submit receipt starts just one evidence interval", async () => {
  const items: Json[] = [];
  const arrived = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  const {line,ready,messages} = open(items,undefined,async body => {
    arrived.resolve();
    await release.promise;
    return accept(body);
  },{},300,100);
  await ready;
  const pending = line.receive({type:"submit",session_id:session,cmid:"fast",text:"words",content:[]});
  await arrived.promise;
  items.push(waiting("fast",{state:{tag:"unknown",attempt_id:"early",link:"/sessions/"+session}}));
  await line.changed(session);
  const latest = () => messages.findLast(m=>m["type"]==="session_updated")?.["session"];
  const early = latest();
  release.resolve();
  await pending;
  expect(early).not.toHaveProperty("resource_wait",expect.stringContaining("Delivery unconfirmed"));
  await Bun.sleep(160);
  expect(latest()).toHaveProperty("resource_wait",expect.stringContaining("Delivery unconfirmed"));
  line.close();
});

test("switching while drafts load leaves the saved edit receipt for the next queue", async () => {
  const cancel = new AbortController();
  let saved = false;
  let cuts = 2;
  const line = new Matrix(new Service(async (path, init) => {
    if (path === "/v1/transcript") return Response.json({ events: [], first: 0, last: 0 });
    const q: unknown = JSON.parse(String(init.body));
    if (!record(q)) throw Error("command");
    switch (q["tag"]) {
      case "list": return Response.json({ tag: "listing", sessions: [summary] });
      case "replace":
        saved = true;
        return accept(q);
      case "history":
        if (saved && cuts-- > 0) return new Response(null, { status: 502 });
        return Response.json({ tag: "record", summary: saved ? { ...summary, drafts: 1 } : summary,
          items: [waiting("a", saved ? { text: "saved" } : {})], queue: { prompts: ["a"] } });
      case "drafts":
        cancel.abort();
        return Response.json({ tag: "drafts", session, items: [] });
      default: throw Error("unexpected read");
    }
  }));
  try {
    await line.connect(() => {}, { drafts: true });
    await line.bootstrap(session);
    await line.receive({ type: "edit_queued", session_id: session, id: "a", text: "saved",
      content: [{ type: "text", text: "saved" }], cmid: "edit-one" });
    expect(saved).toBe(true);
    await line.bootstrap(session, undefined, cancel.signal).catch(() => undefined);
    expect(cancel.signal.aborted).toBe(true);
    const next = await line.bootstrap(session);
    expect(next).toMatchObject({messages: expect.arrayContaining([expect.objectContaining({
      state: "queue:" + session, confirmed: ["edit-one"],
    })])});
    expect(JSON.stringify(await line.bootstrap(session))).not.toContain("edit-one");
  } finally {
    line.close();
  }
});

test("cancel submitted only withdraws its editable owner row, resume_turn never lifts Pause", async () => {
  const origin = {call:"o-1",child:"n-child"};
  const {line,sent,ready,messages}=open([...three,waiting("fixed",{origin})],{prompts:["a","fixed"]},accept);
  await ready;
  await line.receive({type:"resume_turn",session_id:session});
  expect(messages.filter(m=>m["type"]==="error")).toEqual([]);
  for (const cmid of ["b","fixed","missing","a"])
    await line.receive({type:"cancel_submitted",session_id:session,cmid});
  expect(sent).toMatchObject([{tag:"withdraw",session,prompt:"a"}]);
  expect(sent[0]?.["operation"]).not.toBe("a");
  expect(messages.filter(m=>m["type"]==="error")).toEqual([]);
});

test("activate all takes only shown ordinary drafts in order and stops at a lost answer", async () => {
  const sent: Json[] = [];
  const rows = ["one","recovery-held","two","three"].map(id => ({id,text:id,revision:1}));
  const current = {...summary,drafts:4};
  const line = new Matrix(new Service(async (path, init) => {
    if (path === "/v1/transcript") return Response.json({events:[],first:0,last:0});
    const q: unknown = JSON.parse(String(init.body));
    if (!record(q)) throw new Error("fixture");
    if (q["tag"] === "list") return Response.json({tag:"listing",sessions:[current]});
    if (q["tag"] === "history") return Response.json({tag:"record",summary:current,items:[kept("gone")],queue:{prompts:[]}});
    if (q["tag"] === "drafts") return Response.json({tag:"drafts",session,items:rows});
    sent.push(q);
    if (sent.length === 2) throw new Error("lost");
    return accept(q);
  }));
  const messages: Json[] = [];
  await line.connect(m=>messages.push(m),{drafts:true});
  await line.changed(session);
  await line.receive({type:"activate_all_drafts",session_id:session});
  expect(sent).toMatchObject([
    {tag:"prompt",draft:{id:"one",revision:1},text:"one"},
    {tag:"prompt",draft:{id:"two",revision:1},text:"two"},
  ]);
  expect(messages.some(m=>m["type"]==="error")).toBe(true);
});

test("only a proven dispatch parks a late edit as a draft", async () => {
  for (const [rule, drafts, outcome] of [
    ["not accepted: prompt already dispatched", true, "stale"],
    ["not accepted: prompt already dispatched", false, "rejected"],
    ["not accepted: queue changed", true, "rejected"],
    ["not accepted: prompt already dispatched elsewhere?", true, "rejected"],
  ] as const) {
    const { line, ready, messages, sent } = open([waiting("a")], { prompts: ["a"] },
      () => Response.json({ tag: "error", field: "prompt", rule, value: "" }, { status: 409 }),
      { drafts });
    await ready;
    await line.receive({ type: "edit_queued", session_id: session, id: "a", text: "new",
      content: [], cmid: "late" });
    expect(sent.map((q) => q["tag"])).toEqual(["replace"]);
    expect(messages.filter((m) => m["type"] === "command_result")).toMatchObject([
      { session_id: session, cmid: "late", outcome },
    ]);
  }
});

test("a late cancellation reports admission without claiming the worker ran", async () => {
  const reason = "Matrix already accepted this draft for sending. Check the queue or conversation.";
  const service = new Service(async () => new Response(reason, { status: 409 }));
  const request = { session, operation: "cancel", draft: { id: "due", revision: 1 } };
  expect(await service.timeDraft(request)).toEqual({ tag: "refused", reason });
});
