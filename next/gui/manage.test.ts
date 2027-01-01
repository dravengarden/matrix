import { matcher, readObject, textBody, objectValue, objects, readSummary } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { inspect } from "./paths.ts";
import { change, offered } from "./manage.ts";
import { Actions } from "./actions.ts";
import { launchAction, recoverLaunch } from "./reload.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const SESSION = "n-one";
const summary: Json = {
  session: SESSION,
  provider: "codex",
  project: "demo",
  title: "Old",
  created_ms: 1,
  changed_ms: 2,
  last: 0,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 0,
  start: { tag: "ready" },
};
const stored = (asked: Json): Response =>
  Response.json({ tag: "stored", session: SESSION, operation: asked["operation"] });
/** A stand-in that answers each change with the next reply. */
function service(replies: ((asked: Json) => Response)[], row: () => Json = () => summary, items: Json[] = []) {
  const asked: Json[] = [];
  const it = new Service((path, init) => {
    if (path === "/v1/transcript")
      return Promise.resolve(Response.json({ events: [], first: 0, last: 0 }));
    const body: Json = readObject(init.body);
    if (body["tag"] === "list")
      return Promise.resolve(Response.json({ tag: "listing", sessions: [row()] }));
    if (body["tag"] === "history")
      return Promise.resolve(Response.json({ tag: "record", summary: row(), items }));
    asked.push(body);
    const reply = replies.shift();
    if (reply === undefined) return Promise.reject(new Error("cut"));
    return Promise.resolve(reply(body));
  });
  return { it, asked };
}
const cut = (): Response => new Response("", { status: 502 });

test("an older service offers nothing", () => {
  expect(Object.values(offered(undefined))).not.toContain(true);
  expect(offered({ accounts: [], rename: true })).toMatchObject({ rename: true, trash: false });
});

test("Undo is a function of its own", () => {
  expect(offered({ trash: true })["undo"]).toBeUndefined();
  expect(offered({ undo: true })["undo"]).toBe(true);
});

const found = (asked: Json): Response =>
  Response.json({ tag: "lookup_result", operation: asked["operation"], record: { tag: "record", summary, items: [] } });

test("a lost change uses lookup only", async () => {
  const { it, asked } = service([cut, found]);
  expect(await change(it, SESSION, { kind: "rename", title: "New" })).toEqual({ state: "done" });
  expect(asked).toHaveLength(2);
  expect(asked[1]).toEqual({ tag: "lookup", session: SESSION, operation: asked[0]?.["operation"] });
  expect(asked[0]).toMatchObject({ tag: "rename", session: SESSION, title: "New" });
});

test("nothing is called done without its receipt", async () => {
  const lost = service([() => new Response(null, { status: 500 }), () => new Response(null, { status: 401 })]);
  expect((await change(lost.it, SESSION, { kind: "resume" })).state).toBe("unclear");
  expect(lost.asked.map((request) => request["tag"])).toEqual(["resume", "lookup"]);
  const silent = service([cut, cut, stored]);
  expect((await change(silent.it, SESSION, { kind: "rename", title: "New" })).state).toBe("unclear");
  expect(silent.asked).toHaveLength(2);
  const other = service([() => Response.json({ tag: "stored", session: SESSION, operation: "c-x" })]);
  expect((await change(other.it, SESSION, { kind: "rename", title: "New" })).state).toBe("unclear");
  const out = service([() => new Response("", { status: 401 })]);
  expect((await change(out.it, SESSION, { kind: "rename", title: "New" })).state).toBe("refused");
  const bad = service([]);
  expect((await change(bad.it, SESSION, { kind: "rename", title: " " })).state).toBe("refused");
  expect(bad.asked).toEqual([]);
});

test("the page shows the stored title, and a child its own one for renaming", async () => {
  const sent: Json[] = [];
  let row: Json = {
    ...summary,
    parent: "n-parent",
    call: { id: "c-1", purpose: "task", state: "open", notice: "none" },
  };
  const { it } = service([
    (asked) => {
      row = { ...row, title: asked["title"] };
      return stored(asked);
    },
  ], () => row);
  const line = new Matrix(it);
  await line.connect((message) => sent.push(message));
  expect(await line.manage(SESSION, { kind: "rename", title: "New" })).toEqual({ state: "done" });
  expect(sent.findLast((m) => m["type"] === "session_updated")?.["session"]).toMatchObject({
    title: "New",
    next_title: "New",
  });
});

test("a session moves to Trash and back under its own receipts", async () => {
  const sent: Json[] = [];
  let row = summary;
  const { it, asked } = service([
    (one) => {
      row = { ...summary, trashed_ms: 9 };
      return stored(one);
    },
    () => Response.json({ tag: "error", field: "operation", rule: "not accepted: a turn is running, stop it first", value: "" }, { status: 409 }),
    (one) => {
      row = summary;
      return stored(one);
    },
  ], () => row);
  const line = new Matrix(it);
  await line.connect((message) => sent.push(message));
  const shown = () => sent.findLast((m) => m["type"] === "session_updated")?.["session"];
  expect(await line.manage(SESSION, { kind: "trash" })).toEqual({ state: "done" });
  expect(asked[0]).toEqual({ tag: "trash", session: SESSION, operation: asked[0]?.["operation"] });
  expect(shown()).toMatchObject({ trashed_at_ms: 9 });
  expect((await line.manage(SESSION, { kind: "trash" })).state).toBe("refused");
  question.restores(`${textBody(summary["title"])} Restore`);
  expect(await line.manage(SESSION, { kind: "restore" })).toEqual({ state: "done" });
  expect(shown()).not.toHaveProperty("trashed_at_ms");
});

test("a refused start is resumed once under one operation", async () => {
  const { it, asked } = service([cut, found]);
  expect(await change(it, SESSION, { kind: "resume" })).toEqual({ state: "done" });
  expect(asked).toHaveLength(2);
  expect(asked[1]).toEqual({ tag: "lookup", session: SESSION, operation: asked[0]?.["operation"] });
  expect(Object.keys(asked[0] ?? {}).sort()).toEqual(["operation", "session", "tag"]);
  const other = service([stored]);
  expect((await change(other.it, SESSION, { kind: "resume" })).state).toBe("unclear");
});

test("Resume is offered only while the service would take it", async () => {
  const rows: Json[] = [
    { ...summary, start: { tag: "refused", reason: "Machine full" } },
    { ...summary, start: { tag: "refused", reason: "Machine full" }, trashed_ms: 5 },
    { ...summary, start: { tag: "unknown", attempt_id: "a", link: "l" } },
    summary,
  ];
  const shown: unknown[] = [];
  for (const row of rows) {
    const matrix = new Matrix(service([], () => row).it);
    await matrix.connect((message) => {
      if (message["type"] === "sessions") shown.push(message["sessions"]);
    });
  }
  expect(shown).toMatchObject([[{ next_resume: true }], [{}], [{}], [{}]]);
  expect(shown.slice(1).some((list) => JSON.stringify(list).includes("next_resume"))).toBe(false);
});

test("a session only a person starts again says so, and its waiting prompt says why", async () => {
  for (const again of ["offered", "held", "going"] as const) {
    const matrix = new Matrix(service([], () => ({ ...summary, again, holds: ["suspended"] })).it);
    const shown: unknown[] = [];
    await matrix.connect((message) => {
      if (message["type"] === "sessions") shown.push(message["sessions"]);
    });
    expect(shown).toMatchObject([[{ next_again: again, next_holds: ["suspended"] }]]);
  }
});

test("the details of a session come from its row and its place", async () => {
  const get = (path: string) => inspect(new Request(`https://matrix.test/api/sessions/${path}/info`));
  expect(await get(SESSION)).toBe("new");
  expect(await get("sess-old")).toBe("old");
  const place = { tag: "info", session: SESSION, account: "main" };
  const { it, asked } = service([
    () => Response.json({ ...place, machine: "one", source: "/src/demo", directory: "/tree/n-one" }),
    () => Response.json({ ...place, source: "/src/demo" }),
    cut,
  ], () => ({ ...summary, last: 7 }));
  const line = new Matrix(it);
  expect(await line.info(SESSION)).toMatchObject({
    id: SESSION,
    machine_id: "one",
    cwd: "/tree/n-one",
    workspace_source_path: "/src/demo",
    event_count: 7,
    queue_count: 0,
    drafts_count: 0,
    next_info: {
      account: "main",
      machine_id: "one",
      cwd: "/tree/n-one",
      workspace_source_path: "/src/demo",
    },
  });
  expect(asked).toEqual([{ tag: "info", session: SESSION }]);
  expect(await line.info(SESSION)).toMatchObject({ next_info: { cwd: "Not prepared yet" } });
  expect(await line.info(SESSION)).toBeUndefined();
});

test("a muted session says so in its row", async () => {
  const sent: Json[] = [];
  let row = summary;
  const { it, asked } = service([
    (one) => {
      row = { ...summary, muted: true };
      return stored(one);
    },
  ], () => row);
  const line = new Matrix(it);
  await line.connect((message) => sent.push(message));
  expect(await line.manage(SESSION, { kind: "mute", muted: true })).toEqual({ state: "done" });
  expect(asked[0]).toMatchObject({ tag: "mute", session: SESSION, muted: true });
  expect(sent.findLast((m) => m["type"] === "session_updated")?.["session"]).toMatchObject({
    next_muted: true,
  });
});

const update = (position: number, body: Json): Json => ({
  position,
  frame: JSON.stringify({
    type: "runtime",
    frame: {
      type: "worker_event",
      session_id: SESSION,
      worker_epoch: "w",
      runtime_seq: position,
      event: body,
    },
  }),
});
const said = (position: number, text: string): Json =>
  update(position, {
    event: "update",
    update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text } },
  });
const compaction = (position: number, state: string): Json =>
  update(position, {
    event: "update",
    update: { sessionUpdate: "compaction_update", status: state },
  });
const usage = (position: number, used: number): Json =>
  update(position, { event: "context_usage", used, size: 100, raw: { used }, observed_at_ms: 5 });
const marker = (position: number): Json =>
  update(position, { event: "update", update: { sessionUpdate: "context_cleared", at: 7 } });

/** A conversation the page reads whole and then follows. */
function conversation(events: Json[], extra: () => Json, reply?: (asked: Json) => Response) {
  const asked: Json[] = [];
  const row = (): Json => ({ ...summary, last: events.length, ...extra() });
  const it = new Service((path, init) => {
    const body: Json = readObject(init.body);
    if (path === "/v1/transcript") {
      const after = typeof body["after"] === "number" ? body["after"] : 0;
      return Promise.resolve(
        Response.json({ events: events.slice(after), first: 1, last: events.length }),
      );
    }
    if (body["tag"] === "list")
      return Promise.resolve(Response.json({ tag: "listing", sessions: [row()] }));
    if (body["tag"] === "history")
      return Promise.resolve(Response.json({ tag: "record", summary: row(), items: [] }));
    asked.push(body);
    return Promise.resolve((reply ?? stored)(body));
  });
  const sent: Json[] = [];
  const line = new Matrix(it);
  const rows = (): Json[] =>
    sent.flatMap((m) => (m["type"] === "session_updated" ? [objectValue(m["session"])] : []));
  return { line, sent, asked, rows, start: () => line.connect((m) => sent.push(m), { compact: true }) };
}

test("clear asks once, and a page opened later shows the same", async () => {
  const events = [said(1, "old"), usage(2, 70)];
  let context: Json = { context: { used: 70, size: 100 }, clear: true };
  const c = conversation(
    events,
    () => context,
    (asked) => {
      events.push(marker(3));
      context = { clear: true };
      return stored(asked);
    },
  );
  await c.start();
  await c.line.bootstrap(SESSION);
  await c.line.receive({ type: "reset_session", session_id: SESSION });
  expect(c.asked.map((q) => q["tag"])).toEqual(["clear_conversation"]);
  const live = c.sent.filter((m) => m["type"] === "event");
  expect(JSON.stringify(live)).toContain("context_cleared");
  expect(c.rows().at(-1)).toMatchObject({ next_clear: true });
  expect(c.rows().at(-1)).not.toHaveProperty("context_used");
  expect(c.rows().at(-1)).not.toHaveProperty("usage");

  events.push(said(4, "new"));
  const later = conversation(events, () => context);
  await later.start();
  const boot = await later.line.bootstrap(SESSION);
  expect(JSON.stringify(boot)).not.toContain('"old"');
  expect(JSON.stringify(boot)).toContain('"new"');
  expect((objects(boot?.["messages"]))[0]).toMatchObject({ reached_start: true });
});

test("a refused clear says why and is not repeated", async () => {
  const c = conversation(
    [said(1, "old")],
    () => ({ clear: true, activity: "busy" }),
    () => Response.json({ tag: "not_accepted", reason: "a turn is running" }, { status: 409 }),
  );
  await c.start();
  await c.line.bootstrap(SESSION);
  await c.line.receive({ type: "reset_session", session_id: SESSION });
  expect(c.asked).toHaveLength(1);
  expect(c.sent).toContainEqual({
    type: "error",
    session_id: SESSION,
    message: "a turn is running",
  });
  expect(c.rows().at(-1)?.["next_clear"]).toBe("Wait until the turn ends, or stop it first");
});

test("figures from before a compaction are marked until the next report", async () => {
  const events = [usage(1, 70), compaction(2, "in_progress"), compaction(3, "completed")];
  const c = conversation(events, () => ({ context: { used: 70, size: 100 } }));
  await c.start();
  const boot = await c.line.bootstrap(SESSION);
  const row = objectValue(objects(boot?.["messages"]).at(-1)?.["session"]);
  expect(row).toMatchObject({ context_used: 70, usage: { used: 70, observed_at_ms: 5 } });
  expect(typeof (objectValue(row["usage"]))["compacted_at_ms"]).toBe("number");
  events.push(usage(4, 9));
  await c.line.changed(SESSION);
  expect(c.rows().at(-1)?.["usage"]).not.toHaveProperty("compacted_at_ms");
});

test("compact follows the commands of the worker", () => {
  const actions = new Actions(new Service(() => Promise.reject(new Error("cut"))));
  const row = readSummary(summary);
  const list = [{ name: "compact", description: "" }];
  expect(actions.conversation(row, list)).toEqual({});
  actions.reset({ compact: true });
  expect(actions.conversation(row, undefined)).toEqual({});
  expect(actions.conversation(row, list)).toEqual({ next_compact: true });
  expect(actions.conversation(row, "Reading")).toEqual({ next_compact: "Reading" });
  expect(actions.conversation(row, [])).toEqual({
    next_compact: "This agent has no compact command",
  });
});

test("reload needs its offer and an explicit confirmation bound to a known turn", async () => {
  const { it, asked } = service([stored]);
  const line = new Matrix(it);
  await line.connect(() => undefined, { hibernate: true });
  expect((await line.reload(SESSION, "POST", false)).ok).toBe(false);
  await line.connect(() => undefined, { session_reload: true });
  expect(await (await line.reload(SESSION, "GET", false)).json()).toMatchObject({ upgrade_available: false });
  expect((await line.reload(SESSION, "POST", true)).ok).toBe(false);
  expect(asked).toHaveLength(0);
  expect((await line.reload(SESSION, "POST", false)).status).toBe(202);
  expect(asked[0]).toMatchObject({ tag: "hibernate", reload: true, session: SESSION });
  const url = "https://fixture.invalid/api/sessions/n-one/reload";
  expect(await inspect(new Request(url))).toBe("new");
  expect(await inspect(new Request(url + "?confirm_active_turn=true", { method: "POST" }))).toBe("new");
  expect(await inspect(new Request(url + "?upgrade_provider=true", { method: "POST" }))).toBe("refused");
});

import { route } from "./both.ts";
import { machines } from "./placements.ts";
import { question } from "./question.ts";

test("the session menu only offers and posts hibernation when supported", async () => {
  const offer = { accounts: [], projects: [{ name: "demo", machine: "worker" }] };
  expect(machines(offer)[0]).not.toHaveProperty("capabilities");
  expect(machines({ ...offer, hibernate: true, fork: true })[0]).toMatchObject({
    capabilities: { hibernation: true, native_fork: true },
  });
  const path = "https://fixture.invalid/api/sessions/n-one/hibernate";
  expect(await inspect(new Request(path, { method: "POST" }))).toBe("new");
  expect(await inspect(new Request(path))).toBe("refused");
  expect(await inspect(new Request(path + "?reload=true", { method: "POST" }))).toBe("refused");
});

test("title sync uses the mutation id and settles from the stored row", async () => {
  const sent: Json[] = [];
  let row = summary;
  const { it, asked } = service([(q) => {
    row = { ...summary, title: q["title"] };
    return stored(q);
  }], () => row);
  const line = new Matrix(it);
  await line.connect((m) => sent.push(m), { rename: true });
  const message = { type: "sync", state: "title", id: "m-one", name: "rename",
    args: { session_id: SESSION, title: "Second" } };
  expect(route(message, new Set(["new"]), true)).toEqual({ tag: "to", side: "new" });
  await line.receive(message);
  expect(asked).toEqual([{ tag: "rename", session: SESSION, operation: "m-one", title: "Second" }]);
  expect(sent).toContainEqual({ type: "session_updated", session: expect.objectContaining({ title: "Second" }) });
  expect(sent.at(-1)).toMatchObject({ type: "sync_patch", state: "title", confirmed: ["m-one"] });
  await line.receive({ ...message, args: { session_id: "old", title: "bad" } });
  expect(asked).toHaveLength(1);
  expect(sent).toContainEqual(matcher(expect.objectContaining({ type: "command_result", outcome: "rejected", cmid: "m-one" })));
});

test("Trash and Undo validate the whole selection before changing any session", async () => {
  const sent: Json[] = [];
  const { it, asked } = service([stored, stored]);
  const line = new Matrix(it);
  await line.connect((m) => sent.push(m), { trash: true });
  const message = { type: "trash_items", session_ids: [SESSION], folder_ids: [] };
  expect(route(message, new Set(["new"]), true)).toEqual({ tag: "to", side: "new" });
  expect(route(message, new Set(["new", "old"])).tag).toBe("refused");
  await line.receive({ ...message, session_ids: [SESSION, "old"] });
  await line.receive({ ...message, folder_ids: ["folder"] });
  expect(sent.at(-1)).toMatchObject({ type: "error" });
  expect(asked).toHaveLength(0);
  await line.receive(message);
  await line.receive({ ...message, type: "restore_items" });
  expect(sent.at(-1)).toMatchObject({ type: "error" });
  question.restores(`${textBody(summary["title"])} Restore`);
  await line.receive({ ...message, type: "restore_items" });
  expect(asked.map((q) => q["tag"])).toEqual(["trash", "restore_shown"]);
});

test("the original retry route resumes a refused start only after all holds clear", async () => {
  for (const [extra, allowed] of [
    [{}, true], [{ holds: ["suspended"] }, false], [{ again: "held" }, false],
    [{ again: "going" }, false], [{ trashed_ms: 7 }, false],
    [{ start: { tag: "unknown", attempt_id: "a", link: "l" } }, false],
  ] as const) {
    const { it, asked } = service([q => Response.json({ tag: "accepted", session: SESSION,
      operation: q["operation"] })], () => ({
      ...summary, start: { tag: "refused", reason: "Machine full" }, ...extra,
    }));
    const line = new Matrix(it);
    await line.connect(() => undefined, { session_reload: true });
    expect((await line.reload(SESSION, "POST", false)).ok).toBe(allowed);
    expect(asked.map(q => q["tag"])).toEqual(allowed ? ["resume"] : []);
  }
});

test("offline Zion reports each outage once and does not park the session", async () => {
  const message = "Zion is unavailable. Work continues without shared memory.";
  let row: Json = { ...summary, memory_notice: message };
  const { it } = service([], () => row);
  const sent: Json[] = [];
  const line = new Matrix(it);
  await line.connect((m) => sent.push(m));
  const boot = await line.bootstrap(SESSION);
  expect(boot?.["messages"]).toContainEqual({ type: "error", message });
  await line.changed(SESSION);
  expect(sent.filter((m) => m["type"] === "error")).toEqual([]);
  row = summary;
  await line.changed(SESSION);
  row = { ...summary, memory_notice: message };
  await line.changed(SESSION);
  expect(sent.filter((m) => m["type"] === "error")).toEqual([{ type: "error", message }]);
  expect(sent.findLast((m) => m["type"] === "session_updated")?.["session"]).not.toHaveProperty("resource_wait");
});

test("the old Trash action requests an atomic family move only when offered", async () => {
  const { it, asked } = service([stored, stored]);
  const line = new Matrix(it);
  await line.connect(() => undefined, offered({ trash: true, trash_children: true }));
  await line.receive({ type: "delete_session", session_id: SESSION });
  await line.receive({ type: "restore_items", session_ids: [SESSION], folder_ids: [] });
  expect(asked[0]).toMatchObject({ tag: "trash", children: true });
  expect(asked[1]).not.toHaveProperty("children");
  expect(offered({ trash: true, trash_children: true }, false)).not.toHaveProperty("trash_children");
});

test("Reload ends only the unresolved attempt shown, and a later Reload resumes", async () => {
  const attempt = "a".repeat(64);
  let row: Json = { ...summary, issue: {state:"held", input_id:"worker:delivery:"+attempt,reason:"Prompt delivery unknown. Reload."},
    worker:{state:"available",attempt_id:attempt} };
  const ok = (q:Json) => Response.json({tag:"accepted",session:SESSION,operation:q["operation"]});
  const {it,asked} = service([ok,ok],()=>row);
  const line=new Matrix(it);
  await line.connect(()=>undefined,{session_reload:true});
  expect((await line.reload(SESSION,"POST",false)).status).toBe(202);
  expect(asked[0]).toMatchObject({tag:"end_worker",session:SESSION,attempt_id:attempt});
  row={...summary,again:"offered",worker:{state:"ended",attempt_id:attempt}};
  await line.connect(()=>undefined,{session_reload:true});
  expect((await line.reload(SESSION,"POST",false)).status).toBe(202);
  expect(asked.map(q=>q["tag"])).toEqual(["end_worker","resume"]);
});

test("a delayed Reload cannot end a different attempt", async () => {
  const attempt="b".repeat(64);
  let current=attempt;
  const {it,asked}=service([stored],()=>({...summary,issue:{state:"held",input_id:"worker:delivery:"+current,reason:"Reload."},worker:{state:"available",attempt_id:current}}));
  const line=new Matrix(it);
  await line.connect(()=>undefined,{session_reload:true});
  current="c".repeat(64);
  expect((await line.reload(SESSION,"POST",false)).status).toBe(409);
  expect(asked).toHaveLength(0);
});

test("Reload only requests End for the current issue revision, including a lost previous End", async () => {
  const attempt = "e".repeat(64);
  for (const state of ["unknown", "ending", "available", "ended"]) {
    for (const revision of ["0", "21", "01", "bad"]) {
      const input = "worker:end:" + attempt + ":" + revision;
      let latest = input;
      const { it, asked } = service([
        q => Response.json({tag:"accepted",session:SESSION,operation:q["operation"]}),
      ], () => ({ ...summary, issue:{state:"held",input_id:latest,reason:"Reload."},
        worker:{state,attempt_id:attempt} }));
      const line = new Matrix(it);
      await line.connect(() => undefined, {session_reload:true});
      expect(asked).toHaveLength(0);
      latest = "worker:end:" + attempt + ":22";
      expect((await line.reload(SESSION,"POST",false)).status).toBe(409);
      expect(asked).toHaveLength(0);
      latest = input;
      const valid = ["0","21"].includes(revision) && ["unknown","ending"].includes(state);
      expect((await line.reload(SESSION,"POST",false)).status).toBe(valid ? 202 : 409);
      expect(asked).toEqual(valid ? [{tag:"end_worker",session:SESSION,attempt_id:attempt,
        operation:"end-"+attempt+(revision==="0" ? "" : "-"+revision)}] : []);
    }
  }
});

test("missing worker and an End in progress cannot become another Reload or Resume", async () => {
  for (const state of ["unknown","ending"]) {
    const attempt = "a".repeat(64);
    const {it,asked}=service([stored],()=>({...summary,
      issue:{state:"held",input_id:"worker:missing:"+attempt,reason:"Operator check."},
      worker:{state,attempt_id:attempt},start:{tag:"refused",reason:"Missing."}}));
    const line=new Matrix(it);
    await line.connect(()=>undefined,{session_reload:true});
    expect((await line.reload(SESSION,"POST",false)).status).toBe(409);
    expect(asked).toHaveLength(0);
  }
});

test("End acceptance refreshes the full wait reason without assuming exit or resuming",async()=>{
  const attempt="f".repeat(64);
  const pending="End is queued. Background work is still running. Check the session before continuing.";
  let row:Json={...summary,worker:{state:"available",attempt_id:attempt},
    issue:{state:"held",input_id:"worker:delivery:"+attempt,reason:"Prompt delivery unknown. Check before reloading."}};
  const {it,asked}=service([q=>{
    row={...summary,worker:{state:"ending",attempt_id:attempt},
      issue:{state:"held",input_id:"worker:end:"+attempt+":1",reason:pending}};
    return Response.json({tag:"accepted",session:SESSION,operation:q["operation"]});
  }],()=>row);
  const messages:Json[]=[];
  const line=new Matrix(it);
  await line.connect(m=>messages.push(m),{session_reload:true});
  const answer=await line.reload(SESSION,"POST",false);
  expect(answer.status).toBe(202);
  expect(asked.map(q=>q["tag"])).toEqual(["end_worker"]);
  expect(messages.findLast(m=>m["type"]==="session_updated")?.["session"]).toMatchObject({resource_wait:pending});
  line.close();
});

test("a worker check explains the hold and offers no End or automatic recovery",async()=>{
  const attempt="a".repeat(64);
  const reason="Prompt delivery unknown. Check for an open question.";
  const {it,asked}=service([],()=>({...summary,worker:{state:"available",attempt_id:attempt},
    issue:{state:"held",input_id:"worker:check:"+attempt,reason}}));
  const messages:Json[]=[];
  const line=new Matrix(it);
  await line.connect(m=>messages.push(m),{session_reload:true});
  await line.changed(SESSION);
  const row=messages.findLast(m=>m["type"]==="session_updated")?.["session"];
  expect(row).not.toHaveProperty("resource_wait_action");
  expect(row).toMatchObject({resource_wait:reason,next_delivery_check:true});
  expect((await line.reload(SESSION,"POST",false)).status).toBe(409);
  expect(asked).toEqual([]);
  line.close();
});

test("a queued End leaves task controls available and does not claim a turn is running",async()=>{
  const reason="End is queued. Your background work is still running.";
  const {it,asked}=service([],()=>({...summary,activity:"stopping",worker:{state:"ending",attempt_id:"a"},
    issue:{state:"held",input_id:"end:"+SESSION+":8",reason}}));
  const messages:Json[]=[];
  const line=new Matrix(it);
  await line.connect(m=>messages.push(m),{session_reload:true});
  await line.changed(SESSION);
  const row=messages.findLast(m=>m["type"]==="session_updated")?.["session"];
  expect(row).toMatchObject({resource_wait:reason,status:"running",next_delivery_check:true});
  expect(row).not.toHaveProperty("resource_wait_action");
  expect(line.hasWorker(SESSION)).toBe(true);
  expect((await line.reload(SESSION,"POST",true)).status).toBe(409);
  expect(asked).toEqual([]);
  line.close();
});

test("a start without a worker has one sentence and one button", async () => {
  const attempt = "a".repeat(64), item = (reason: string, tag = "unavailable") =>
    ({prompt:"saved",text:"Only once",state:tag === "held" ? {tag,reason} : {tag:"waiting",reason:{tag,reason}}});
  const worker = {state:"unknown",attempt_id:attempt};
  const failed = (reason: string) => ({...summary,provider:"codex",queued:1,start:{tag:"refused",reason},
    issue:{state:"held",input_id:attempt,reason:"Machine start failed. "+reason}});
  const program = "no worker executable registered for generation worker-1";
  const lost = {...summary,provider:"codex",queued:1,start:{tag:"unknown",attempt_id:attempt,link:"/",reason:program},
    worker,issue:{state:"held",input_id:attempt,reason:"Machine start failed. "+program}};
  const checking = "Not sent yet. Checking whether the session started. If this takes more than a minute, reload the session runtime";
  for (const [row, items, next_start, resource_wait] of [
    [failed(program), [item(program)], "failed", "Not sent. The session did not start"],
    [failed("No worker started."), [item("No worker started.")], "failed", "Not sent. The session did not start"],
    [failed("Machine full"), [item("Machine full")], "failed", "Not sent. The session did not start: Machine full"],
    [{...failed(program),queued:0}, [], "failed", "The session did not start"],
    [{...summary,provider:"codex",queued:1,start:lost.start,again:"offered"}, [item("stopped")], "failed", "Not sent. The session did not start"],
    [lost, [item("Do not resend.","held")], "checking", checking],
    [{...lost,issue:{...lost.issue,input_id:"worker:force:end:"+SESSION+":1"}}, [item("Do not resend.","held")], "checking", checking],
  ] as const) {
    const {it} = service([],()=>row,[...items]);
    const shown: Json[] = [];
    const line = new Matrix(it);
    await line.connect(m => { if (m["type"] === "sessions") shown.push(...(m["sessions"] as Json[])); },{session_reload:true});
    expect(shown.at(-1)).toMatchObject({next_start,resource_wait,resource_wait_action:"reload"});
    line.close();
  }
});

test("a message to a session whose start failed starts it, once", async () => {
  const ok = (tag: string) => (q: Json) => Response.json({tag,session:SESSION,operation:q["operation"]});
  for (const [start, paused, tags] of [
    [{tag:"refused",reason:"Machine full"}, false, ["prompt","resume"]],
    [{tag:"refused",reason:"Machine full"}, true, ["prompt"]],
    [{tag:"unknown",attempt_id:"a".repeat(64),link:"/"}, false, ["prompt"]],
    [{tag:"ready"}, false, ["prompt"]],
  ] as const) {
    const {it,asked} = service([ok("accepted"),ok("stored")],()=>({...summary,start,queued:1,...(paused ? {paused} : {})}));
    const line = new Matrix(it);
    await line.connect(()=>undefined,{session_reload:true});
    await line.receive({type:"submit",session_id:SESSION,cmid:"next-"+start.tag+String(paused),text:"Go on",content:[]});
    expect(asked.map(q=>q["tag"])).toEqual([...tags]);
    line.close();
  }
});

test("Reload of a lost start needs separate, current End and End anyway decisions, then resumes", async () => {
  const attempt = "a".repeat(64);
  const end = "end:" + SESSION + ":1";
  const previous = globalThis.matrixLaunchAsk;
  const labels: string[] = [];
  let yes = false;
  globalThis.matrixLaunchAsk = async q => { labels.push(q.confirm); return yes; };
  try {
    for (const provider of ["codex", "antigravity"]) {
      const lost = { ...summary, provider, queued:1, start:{tag:"unknown",attempt_id:attempt,link:"/"},
        worker:{state:"unknown",attempt_id:attempt}, issue:{state:"held",input_id:attempt,reason:"Start unconfirmed."} };
      let row: Json = lost;
      const ok = (q:Json) => Response.json({tag:"accepted",session:SESSION,operation:q["operation"]});
      const {it,asked} = service([ok,ok,ok],()=>row);
      const line=new Matrix(it);
      const refresh = () => line.connect(()=>undefined,{session_reload:true});
      const press = () => line.reload(SESSION,"POST",false);
      await refresh();
      yes=false;
      expect((await press()).ok).toBeFalse();
      expect(labels.at(-1)).toBe("End");
      yes=true;
      expect((await press()).status).toBe(202);
      expect(asked[0]).toMatchObject({tag:"end_worker", attempt_id:attempt});
      row={...lost,issue:{state:"held", input_id:end,reason:"Waiting for reply"}};
      await refresh();
      expect((await press()).ok).toBeFalse();
      row={...lost,issue:{state:"held",input_id:"worker:force:"+end,reason:"Check worker"}};
      await refresh();
      const saved=row;
      row=summary;
      expect((await press()).ok).toBeFalse();
      row=saved;
      await refresh();
      expect((await press()).status).toBe(202);
      expect(labels.at(-1)).toBe("End anyway");
      expect(asked[1]).toMatchObject({tag:"end_anyway",end_id:end});
      row={...summary,provider,start:lost.start,again:"offered",queued:1};
      await refresh();
      expect((await press()).status).toBe(202);
      // The Reload dialog was the only question.
      expect(labels.at(-1)).toBe("End anyway");
      expect(asked.map(q=>q["tag"])).toEqual(["end_worker","end_anyway","resume"]);
      line.close();
    }
  } finally {
    globalThis.matrixLaunchAsk=previous;
  }
});

test("Reload after the worker returns targets End again, never Stop or Resume", async () => {
  const previous = globalThis.matrixLaunchAsk;
  const choices: string[] = [];
  globalThis.matrixLaunchAsk = async q => { choices.push(q.confirm); return true; };
  try {
    for (const state of ["available","unknown"]) {
      const attempt = "a".repeat(64);
      const row = { ...summary, activity:"busy", worker:{state,attempt_id:attempt},
        issue:{state:"held", input_id:"worker:returned:end:"+SESSION+":1",reason:"Worker returned."} };
      const ok = (q:Json) => Response.json({tag:"accepted",session:SESSION,operation:q["operation"]});
      const {it,asked} = service([ok],()=>row);
      const line = new Matrix(it);
      await line.connect(()=>undefined,{session_reload:true});
      const req = new Request("https://example.invalid/api/sessions/"+SESSION+"/reload?confirm_active_turn=true",{method:"POST"});
      expect((await line.reload(SESSION,"POST",true,req)).status).toBe(202);
      expect(choices).toEqual(["End again"]);
      expect(asked).toEqual([matcher(expect.objectContaining({tag:"end_worker",attempt_id:attempt}))]);
      line.close();
      choices.length = 0;
    }
  } finally {
    globalThis.matrixLaunchAsk = previous;
  }
});

test("Reload rechecks each condition after confirmation", async () => {
  const previous = globalThis.matrixLaunchAsk;
  const {it, asked} = service([]);
  const attempt_id = "a".repeat(64);
  const worker = {state:"unknown",attempt_id};
  const issue = {state:"held", input_id:"worker:returned:end:"+SESSION+":1", reason:"Worker returned."};
  const row = {...summary, worker, issue};
  const resume = {...summary, start:{tag:"unknown",link:"/",attempt_id},again:"offered"};
  const action = (r: Json) => launchAction(readSummary(r));
  for (const state of ["ended","ending"])
    expect(action({...row,worker:{...worker,state}})).toBeUndefined();
  expect(action({...row,holds:["account"]})).toBeUndefined();
  expect(action({...row,start:{tag:"unknown",link:"/",attempt_id:"b".repeat(64)},
    issue:{...issue,input_id:"b".repeat(64)}})).toBeUndefined();
  try {
    async function stale(before: Json, after: Json, abort = false) {
      const controller = new AbortController();
      let confirmed = false;
      globalThis.matrixLaunchAsk = async () => {
        confirmed = true;
        if (abort) controller.abort();
        return true;
      };
      const response = await recoverLaunch(it, readSummary(before),
        async () => ({summary:readSummary(after)}),
        async () => { throw Error("unexpected Resume"); }, controller.signal);
      // Resume sends nothing twice and ends nothing, so it asks nothing more.
      expect(confirmed).toBe(launchAction(readSummary(before)) !== "Resume");
      expect(response.status).toBe(409);
    }
    await stale(row,row,true);
    await stale(row,{...row,worker:{...worker,state:"ending"}});
    await stale(row,{...row,issue:{...issue,input_id:issue.input_id+"2"}});
    await stale(row,{...row,worker:{...worker,attempt_id:"b".repeat(64)}});
    await stale(resume,{...resume,start:{tag:"unknown",link:"/",attempt_id:"b".repeat(64)}});
    await stale(resume,{...resume,session:"n-other"});
    expect(asked).toEqual([]);
  } finally {
    globalThis.matrixLaunchAsk = previous;
  }
});

test("Reload offers a fresh worktree without reusing a held directory or resending", async () => {
  const previous = globalThis.matrixLaunchAsk;
  try {
    for (const [provider,changed] of [["codex",true],["codex",false],["antigravity",false]] as const) {
      const fresh=provider==="codex";
      const issue = {input_id:"worktree-"+"a".repeat(32),state:"held",reason:"The worktree existed already and may be incomplete."};
      const row = {...summary,provider,start:{tag:"held",reason:issue.reason},issue};
      const id = issue.input_id;
      let askedOnce = 0;
      globalThis.matrixLaunchAsk = async q => {
        ++askedOnce;
        expect(q.confirm).toBe(fresh ? "新建工作目录" : "重试准备");
        if (changed) issue.input_id="worktree-"+"b".repeat(32);
        return true;
      };
      const {it,asked}=service([q=>Response.json({tag:"accepted",session:SESSION,operation:q["operation"]})],()=>row);
      const line = new Matrix(it);
      const messages:Json[]=[];
      await line.connect(m=>messages.push(m),{session_reload:true});
      await line.changed(SESSION);
      expect(messages.findLast(m=>m["type"]==="session_updated")?.["session"]).toMatchObject({resource_wait_action:"reload"});
      try {
        expect((await line.reload(SESSION,"POST",false)).status).toBe(changed?409:202);
        expect(askedOnce).toBe(1);
        expect(asked).toEqual(changed?[]:[matcher(expect.objectContaining({tag:"reevaluate",session:SESSION,input_id:(fresh?"fresh:":"retry:")+id}))]);
      } finally { line.close(); }
    }
  } finally { globalThis.matrixLaunchAsk = previous; }
});
