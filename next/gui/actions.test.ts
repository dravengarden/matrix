import { expect, test } from "bun:test";
import { record } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const session = "n-recorded";
const summary = {
  title: "recording",
  created_ms: 1,
  changed_ms: 2,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 0,
  last: 0,
  session,
  provider: "codex",
  start: { tag: "ready" },
};
const history = { tag: "record", summary, items: [] };
const object = (value: unknown): Json => {
  if (!record(value)) throw new Error("expected object");
  return value;
};
const parse = (text: unknown): Json => {
  if (typeof text !== "string") throw new Error("expected JSON text");
  return object(JSON.parse(text));
};
test("only advertised options and uploads appear, option changes require the offered setting", async () => {
  const changes: Json[] = [];
  const options = [{ id: "model", type: "select", options: [{ value: "large", name: "Large" }] }];
  let enabled = false;
  const messages: Json[] = [];
  const line = new Matrix(
    new Service(async (path, init) => {
      if (path === "/v1/projects")
        return Response.json({ uploads: enabled, session_options: enabled });
      const body = parse(init.body);
      if (body["tag"] === "list")
        return Response.json({ tag: "listing", sessions: [{ ...summary, options }] });
      if (body["tag"] === "set_option") {
        changes.push(body);
        return Response.json({ tag: "stored", operation: body["operation"], session });
      }
      return Response.json({ ...history, summary: { ...summary, options } });
    }),
  );
  const option = {
    type: "set_config_option",
    session_id: session,
    config_id: "model",
    value: "large",
  };
  await line.connect((m) => messages.push(m));
  await line.receive(option);
  expect(changes).toHaveLength(0);
  expect(JSON.stringify(messages)).not.toContain("next_options");
  enabled = true;
  await line.connect((m) => messages.push(m), { session_options: enabled, uploads: enabled });
  expect(JSON.stringify(messages)).toContain("next_options");
  expect(JSON.stringify(messages)).toContain("next_uploads");
  await line.receive({ ...option, config_id: "mode" });
  await line.receive(option);
  expect(changes).toMatchObject([{ tag: "set_option", option: "model", value: "large", session }]);
});
test("Steer pins the running prompt, and after a lost answer even a reload permits lookup only", async () => {
  const writes: Json[] = [];
  const saved = new Map<string, string>();
  const messages: Json[] = [];
  const open = async () => {
    const line = new Matrix(
      new Service(async (path, init) => {
        if (path === "/v1/projects") return Response.json({});
        const body = parse(init.body);
        if (body["tag"] === "list")
          return Response.json({
            tag: "listing",
            sessions: [{ ...summary, steer: { prompt: "p" } }],
          });
        writes.push(body);
        throw new Error("lost");
      }),
      {
        getItem: (key) => saved.get(key) ?? null,
        setItem: (key, value) => {
          saved.set(key, value);
        },
      },
    );
    await line.connect((m) => messages.push(m));
    return line;
  };
  const line = await open();
  expect(JSON.stringify(messages)).toContain("next_steer_prompt");
  await line.steer(session, "other", "hint", "intent");
  expect(writes).toHaveLength(0);
  expect((await line.steer(session, "p", "hint", "intent")).state).toBe("unclear");
  expect((await (await open()).steer(session, "p", "hint", "intent")).state).toBe("unclear");
  expect(writes).toEqual([
    { tag: "steer", session, prompt: "p", operation: "intent", text: "hint" },
    { tag: "lookup", session, operation: "intent" },
  ]);
});
test("no upload offer prevents PUT and prompt creation even on a stale submit", async () => {
  const writes: string[] = [];
  const messages: Json[] = [];
  const line = new Matrix(
    new Service(async (path, init) => {
      if (init.method !== "PUT" && parse(init.body)["tag"] === "list")
        return Response.json({ tag: "listing", sessions: [summary] });
      writes.push(path);
      throw new Error("not offered");
    }),
  );
  await line.connect((m) => messages.push(m));
  await line.receive({
    type: "submit",
    session_id: session,
    cmid: "image",
    text: "look",
    content: [{ type: "image", mimeType: "image/png", data: "AQ==" }],
  });
  expect(writes).toEqual([]);
  expect(messages.at(-1)).toMatchObject({ outcome: "rejected", cmid: "image" });
});

test("Steer admits a single targeted write and lookup returns the exact retained state", async () => {
  const writes: Json[] = [];
  const saved = new Map<string, string>();
  let text = "keep this hint";
  const line = new Matrix(
    new Service(async (_, init) => {
      const body = parse(init.body);
      if (body["tag"] === "list")
        return Response.json({
          tag: "listing",
          sessions: [{ ...summary, steer: { prompt: "current" } }],
        });
      writes.push(body);
      if (body["tag"] === "steer")
        return Response.json({ tag: "accepted", session, operation: "one" });
      return Response.json({
        tag: "lookup_result",
        operation: "one",
        record: {
          ...history,
          items: [
            {
              prompt: "current",
              text: "original",
              state: { tag: "running" },
              steers: [{ operation: "one", text, state: "taken" }],
            },
          ],
        },
      });
    }),
    {
      getItem: (key) => saved.get(key) ?? null,
      setItem: (key, value) => {
        saved.set(key, value);
      },
    },
  );
  await line.connect(() => {});
  expect((await line.steer(session, "current", "/reset", "one")).state).toBe("not_delivered");
  expect((await line.steer(session, "current", text, "one")).state).toBe("waiting");
  expect((await line.steer(session, "current", text, "one")).state).toBe("taken");
  text = "different";
  expect((await line.steer(session, "current", "keep this hint", "one")).state).toBe("unclear");
  expect(writes.map((w) => w["tag"])).toEqual(["steer", "lookup", "lookup"]);
});
test("the chosen access mode is shown at once, and what the worker still reports beside it", async () => {
  const changes: Json[] = [];
  const messages: Json[] = [];
  const list = [
    { value: "read-only", name: "Read-only" },
    { value: "agent-full-access", name: "Full access" },
  ];
  const options = [{ id: "mode", currentValue: "agent-full-access", options: list }];
  let mode: string | undefined;
  const row = () => ({ ...summary, options, ...(mode === undefined ? {} : { mode }) });
  const line = new Matrix(
    new Service(async (_path, init) => {
      const body = parse(init.body);
      if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [row()] });
      if (body["tag"] === "set_option") {
        changes.push(body);
        return Response.json({ tag: "stored", operation: body["operation"], session });
      }
      return Response.json({ ...history, summary: row() });
    }),
  );
  const choose = (value: string) =>
    line.receive({ type: "set_config_option", session_id: session, config_id: "mode", value });
  const last = (type: string) => messages.filter((m) => m["type"] === type).at(-1);
  // An older service names no mode. The worker's own report stays readable.
  await line.connect((m) => messages.push(m), { session_options: true });
  await choose("read-only");
  expect(changes).toHaveLength(0);
  expect(JSON.stringify(messages)).not.toContain("next_mode");
  mode = "agent-full-access";
  await line.connect((m) => messages.push(m));
  await line.changed(session);
  expect(last("config_options")).toMatchObject({
    options: [{ currentValue: "agent-full-access" }],
  });
  await choose("everything");
  await choose("read-only");
  expect(changes).toMatchObject([{ option: "mode", value: "read-only", session }]);
  mode = "read-only";
  await line.changed(session);
  expect(last("config_options")).toMatchObject({ options: [{ currentValue: "read-only" }] });
  expect(last("session_updated")).toMatchObject({
    session: { next_mode: true, next_mode_now: "agent-full-access" },
  });
});

test("a thin list between the picker and Steer does not erase the open turn", async () => {
  const target = { worker_epoch: "w", turn_id: "first" };
  const busy = { ...summary, activity: "busy" };
  const writes: Json[] = [];
  const line = new Matrix(new Service(async (path, init) => {
    if (path === "/v1/transcript") return Response.json({ events: [], first: 0, last: 0 });
    const q = parse(init.body);
    if (q["tag"] === "list") return Response.json({ tag: "listing", sessions: [busy] });
    if (q["tag"] === "history") return Response.json({
      ...history, summary: { ...busy, steer: { prompt: "running", target } },
    });
    writes.push(q);
    return Response.json({ tag: "accepted", session, operation: "guide" });
  }));
  let opened = false;
  let result: Promise<Response> | undefined;
  await line.connect(message => {
    if (opened && message["type"] === "sessions") {
      result = line.delivery(session, "prompt", undefined, new Request("https://example.invalid", {
        method: "POST", body: JSON.stringify({ operation: "guide", text: "guide-one",
          content: [], delivery: "current_turn", target }),
      }));
    }
  });
  await line.bootstrap(session);
  opened = true;
  await line.refresh(new AbortController().signal);
  expect(await (await result)?.json()).toEqual({ status: "pending" });
  expect(writes).toMatchObject([{ tag: "steer", session, prompt: "running", target }]);
});

test("delivery menu binds the worker and turn, then only observes the receipt", async () => {
  const target = { worker_epoch: "w", turn_id: "turn" };
  const writes: Json[] = [];
  const line = new Matrix(new Service(async (_path, init) => {
    const body = parse(init.body);
    if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [
      { ...summary, activity: "busy", steer: { prompt: "p", target } },
    ] });
    writes.push(body);
    if (body["tag"] === "steer") return Response.json({ tag: "accepted", session, operation: "hint" });
    return Response.json({ tag: "lookup_result", operation: "hint", record: { ...history, items: [{
      prompt: "p", text: "hello", state: { tag: "running" },
      steers: [{ operation: "hint", text: "note", state: "taken" }],
    }] } });
  }));
  await line.connect(() => undefined);
  const url = "https://example.invalid";
  const post = (turn_id: string) => line.delivery(session, "prompt", undefined, new Request(url, {
    method: "POST", body: JSON.stringify({ text: "note", content: [], operation: "hint",
      delivery: "current_turn", target: { ...target, turn_id } }),
  }));
  expect(await (await post("other")).json()).toMatchObject({ status: "not_delivered" });
  expect(writes).toEqual([]);
  expect(await (await post("turn")).json()).toMatchObject({ status: "pending" });
  expect(await (await line.delivery(session, "delivery", "hint", new Request(url))).json()).toMatchObject({ status: "injected" });
  expect(writes.map((w) => w["tag"])).toEqual(["steer","lookup"]);
  expect(writes[0]?.["target"]).toEqual(target);
});

test("the picker cannot silently downgrade checkpoint to immediate steering", async () => {
  const target = { worker_epoch: "w", turn_id: "t" };
  for (const checkpoint of [false, true]) {
    const writes: Json[] = [];
    const line = new Matrix(new Service(async (_path, init) => {
      const body = parse(init.body);
      if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [
        { ...summary, activity: "busy", steer: { prompt: "p", target, checkpoint } },
      ] });
      writes.push(body);
      return Response.json({ tag: "accepted", operation: "x", session });
    }));
    await line.connect(() => undefined);
    const res = await line.delivery(session, "prompt", undefined, new Request("https://example.invalid", {
      method: "POST", body: JSON.stringify({ target, text: "note", content: [], operation: "x", delivery: "next_checkpoint" }),
    }));
    expect(await res.json()).toMatchObject({ status: checkpoint ? "pending" : "not_delivered" });
    if (checkpoint) expect(writes[0]).toMatchObject({ checkpoint, target });
    else expect(writes).toHaveLength(0);
  }
});

test("wrap-up advertises a pinned turn without promising text injection", async () => {
  const target = { worker_epoch: "w", turn_id: "turn" };
  const line = new Matrix(new Service(async (_path, init) => {
    expect(parse(init.body)["tag"]).toBe("list");
    return Response.json({ tag: "listing", sessions: [{...summary, activity:"busy",wrap:target}] });
  }));
  await line.connect(() => undefined);
  const req=new Request("https://example.invalid");
  const options=await line.delivery(session,"delivery-options",undefined,req);
  const body: unknown = await options.json();
  expect(body).toMatchObject({ target, steer: false, wrap_up_steering: true });
  expect(body).not.toHaveProperty("wrap_up_queued_supported");
  expect(body).not.toHaveProperty("wrap_up_draft_supported");
});

test("held delivery is visible and cannot fall back to the next turn", async () => {
  const target = { worker_epoch: "w", turn_id: "turn" };
  const sent: Json[] = [];
  const line = new Matrix(new Service(async (_path, init) => {
    const body = parse(init.body);
    sent.push(body);
    return Response.json({ tag: "listing", sessions: [
      { ...summary, activity: "busy", holds: ["suspended"], steer: { prompt: "p", target } },
    ] });
  }));
  await line.connect(() => undefined);
  const url = "https://example.invalid";
  const options = await line.delivery(session, "delivery-options", undefined, new Request(url));
  expect(await options.json()).toMatchObject({ hold: "suspended", status: "busy" });
  const response = await line.delivery(session, "prompt", undefined, new Request(url, {
    method: "POST",
    body: JSON.stringify({ text: "note", content: [], operation: "hint", delivery: "current_turn", target }),
  }));
  expect(await response.json()).toEqual({ status: "not_delivered" });
  expect(sent.map(body => body["tag"])).toEqual(["list"]);
});

test("steering replay after reload checks only the original receipt even after the turn ends", async () => {
  const writes: Json[] = [];
  const target = { worker_epoch: "w", turn_id: "turn" };
  const saved = new Map<string, string>();
  const service = new Service(async (_path, init) => {
    const body = parse(init.body);
    if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [
      writes.length > 0 ? summary : { ...summary, activity: "busy", steer: { prompt: "p", target } },
    ] });
    writes.push(body);
    return new Response(null, { status: 502 });
  });
  const attempt = async (text: string, full = false): Promise<unknown> => {
    const line = new Matrix(service, {
      getItem: key => saved.get(key) ?? null,
      setItem(key, value) {
        if (full) throw new Error("full");
        saved.set(key, value);
      },
    });
    await line.connect(() => undefined);
    return (await line.delivery(session, "prompt", undefined, new Request("https://example.invalid", {
      method: "POST",
      body: JSON.stringify({ text, operation: "hint", content: [], delivery: "current_turn", target }),
    }))).json();
  };
  expect(await attempt(" /reset")).toEqual({ status: "not_delivered" });
  expect(await attempt("hint", true)).toEqual({ status: "unknown" });
  expect(writes).toEqual([]);
  expect(await attempt("hint")).toEqual({ status: "unknown" });
  expect(await attempt("hint")).toEqual({ status: "unknown" });
  expect(writes.map(body => body["tag"])).toEqual(["steer", "lookup"]);
});

test("the original picker reads saved next-turn choices, never an unoffered value", async () => {
  const options = [
    { id: "model", currentValue: "a", nextValue: "b", options: [{ value: "a" }, { value: "b" }] },
    { id: "reasoning_effort", currentValue: "medium", nextValue: "high", options: [{ value: "high" }] },
    { id: "other", currentValue: "x", nextValue: "y", options: [{ value: "y" }] },
    { id: "thought_level", currentValue: "low", nextValue: "missing", options: [{ value: "low" }] },
  ];
  const line = new Matrix(new Service(async (_, init) => {
    const row = { ...summary, options };
    return Response.json(parse(init.body)["tag"] === "list"
      ? { tag: "listing", sessions: [row] }
      : { ...history, summary: row });
  }));
  for (const enabled of [false, true]) {
    const messages: Json[] = [];
    await line.connect((m) => messages.push(m), { session_options: enabled });
    await line.changed(session);
    expect(messages.filter((m) => m["type"] === "config_options").at(-1)).toMatchObject({
      options: [
        { currentValue: enabled ? "b" : "a" }, { currentValue: enabled ? "high" : "medium" },
        { currentValue: "x" }, { currentValue: "low" },
      ],
    });
  }
});

test("queue editing mirrors the server token and a different device's release", async () => {
  const messages: Json[] = [];
  const writes: Json[] = [];
  let editing: unknown;
  const line = new Matrix(new Service(async (path, init) => {
    const q = parse(init.body);
    if (path === "/v1/queue/lease") {
      writes.push(q);
      if (q["action"] === "acquire") editing = q["editing"];
      return new Response(null, { status: 204 });
    }
    if (q["tag"] === "list") return Response.json({ tag: "listing", sessions: [summary] });
    return Response.json({ ...history, queue: { prompts: ["a"], editing } });
  }));
  const edit = { type: "set_queue_editing", session_id: session, id: "a", token: "ours" };
  const send = (event: Json): void => { messages.push(event); };
  await line.connect(send);
  await line.receive(edit);
  expect(writes).toHaveLength(0);
  await line.connect(send, { queue_lease: true });
  try {
    await line.receive(edit);
    const value = () => object(messages.findLast((m) => m["state"] === "queue:" + session)?.["value"]);
    expect(value()).toMatchObject({ editing: "a", editing_token: "ours" });
    editing = { id: "a", token: "theirs" };
    await line.changed(session);
    expect(value()).toMatchObject({ editing: "a", editing_token: "theirs" });
    await line.receive({ ...edit, id: null });
    expect(writes[1]).toMatchObject({ action: "release", owner: writes[0]?.["owner"], editing: { id: "a", token: "ours" } });
    expect(value()).toMatchObject({ editing: "a", editing_token: "theirs" });
    editing = undefined;
    await line.changed(session);
    expect(value()).toMatchObject({ editing: null, editing_token: null });
  } finally {
    line.close();
  }
});

test("a saved steer sends one request and a lost reply only checks that operation", async () => {
  const target = { worker_epoch: "w", turn_id: "turn" };
  const running = { ...summary, activity: "busy", drafts: 7, steer: { prompt: "one", target } };
  for (const kind of ["queued", "draft"]) {
    const writes: Json[] = [];
    const line = new Matrix(new Service(async (_path, init) => {
      const q = parse(init.body);
      switch (q["tag"]) {
        case "list": return Response.json({ tag: "listing", sessions: [running] });
        case "drafts": return Response.json({ tag: "drafts", session, items: [{ id: "draft", revision: 7, text: "hello" }] });
        case "history": return Response.json({ ...history, summary: running, queue: { prompts: ["queued"] },
          items: [{ prompt: "queued", text: "hello", state: { tag: "waiting", reason: { tag: "queued" } } }] });
        default:
          writes.push(q);
          if (q["tag"] === "steer") throw new Error("disconnected");
          return Response.json({ tag: "lookup_result", operation: "once", record: { ...history, items: [{
            prompt: "one", text: "work", state: { tag: "running" },
            steers: [{ operation: "once", text: "hello", state: "unclear" }],
          }] } });
      }
    }));
    const post = async (text: string) : Promise<unknown> => (await line.delivery(session, "prompt", undefined,
      new Request("https://fixture.invalid", { method: "POST", body: JSON.stringify({
        operation: "once", delivery: "current_turn", text, content: [], target, consume_source: { kind, id: kind },
      }) }))).json();
    await line.connect(() => {});
    await line.changed(session);
    expect(await post("hello")).toEqual({ status: "not_delivered" });
    await line.connect(() => {}, { steer_source: true, drafts: true });
    await line.changed(session);
    expect(await post("wrong")).toEqual({ status: "not_delivered" });
    expect(await post("hello")).toEqual({ status: "unknown" });
    expect(await post("hello")).toEqual({ status: "unknown" });
    expect(writes.map((q) => q["tag"])).toEqual(["steer", "lookup"]);
    expect(writes[0]?.["consume_source"]).toEqual({ kind, id: kind, ...(kind === "draft" ? { revision: 7 } : {}) });
    expect(writes[1]).toEqual({ tag: "lookup", session, operation: "once" });
    line.close();
  }
});

test("delivery options and policy use the selected session and expose conflicts", async () => {
  const calls: Json[] = [];
  const current = {mode:"tool_boundary",revision:2};
  const line = new Matrix(new Service(async (path, init) => {
    const q = parse(init.body);
    if (q["tag"] === "list") return Response.json({tag:"listing",sessions:[summary]});
    expect(path).toBe("/v1/delivery-policy");
    calls.push(q);
    return Response.json(current,{status:q["policy"] !== undefined ? 409 : 200});
  }));
  const url="https://example.invalid";
  const put=()=>line.delivery(session,"delivery-policy",undefined,new Request(url,{method:"PUT",body:JSON.stringify({mode:"steer",revision:1})}));
  await line.connect(()=>undefined,{});
  expect((await put()).ok).toBe(false);
  expect(calls).toHaveLength(0);
  await line.connect(()=>undefined,{delivery_policy:true});
  const options=await line.delivery(session,"delivery-options",undefined,new Request(url));
  expect(await options.json()).toMatchObject({policy:current});
  const saved=await put();
  expect(saved.status).toBe(409);
  expect(await saved.json()).toEqual(current);
  expect(calls).toEqual([{session},{session,policy:{mode:"steer",revision:1}}]);
});


test("a delivery policy write never reports success for a mismatched receipt", async () => {
  let writes = 0;
  const service = new Service(async () => {
    writes++;
    return Response.json({ mode: "next_turn", revision: 8 });
  });
  const answer = await service.deliveryPolicy(session, { mode: "steer", revision: 7 });
  expect(answer instanceof Response && answer.status).toBe(503);
  expect(writes).toBe(1);
});

test("restoration between history and draft reads keeps the receipt line connected", async () => {
  const messages: Json[] = [];
  const reads: string[] = [];
  let revision = 2;
  const line = new Matrix(new Service(async (_path, init) => {
    const q = parse(init.body);
    reads.push(String(q["tag"]));
    if (q["tag"] === "list") return Response.json({ tag: "listing", sessions: [summary] });
    if (q["tag"] === "history")
      return Response.json({ ...history, summary: { ...summary, drafts: revision } });
    if (q["tag"] === "drafts" && q["expected"] === 2) {
      revision = 3;
      return Response.json({ tag: "error", field: "operation", value: "", rule: "this draft was changed, sent or deleted on another device" }, { status: 409 });
    }
    if (q["tag"] === "drafts" && q["expected"] === 3)
      return Response.json({ tag: "drafts", session, items: [{ id: "saved", revision, text: "returned" }] });
    throw new Error("unexpected request");
  }));
  await line.connect((m) => messages.push(m), { steer_source: true, drafts: true, draft_order: true });
  reads.length = 0;
  await line.changed(session);
  expect(reads).toEqual(["history", "drafts", "history", "drafts"]);
  expect(messages.findLast((m) => m["state"] === "queue:" + session)?.["value"])
    .toMatchObject({ drafts: [{ id: "saved", revision: 3, text: "returned" }] });
  line.close();
});

test("only unresolved Steers occupy the wait area and a sending Steer explains the missing choice", async () => {
  const messages: Json[] = [];
  const line = new Matrix(new Service(async (_, init) => {
    if (parse(init.body)["tag"] === "list") return Response.json({tag:"listing",sessions:[summary]});
    return Response.json({...history,summary:{...summary,activity:"busy"},items:[{
      prompt:"running",text:"start",state:{tag:"running"},steers:[
        {operation:"a",state:"taken",text:"past"},
        {operation:"b",state:"unclear",text:"check this"},
        {operation:"c",state:"sending",text:"wait for this"},
      ],
    }]});
  }));
  await line.connect(m=>messages.push(m));
  await line.changed(session);
  const wait = object(messages.findLast(m=>m["type"]==="session_updated")?.["session"])["resource_wait"];
  expect(wait).not.toContain("past");
  expect(wait).toContain("check this");
  expect(wait).toContain("Wait for this Steer");
  line.close();
});

test("capacity wait uses titles from the same list even for later rows", async () => {
  const reason = "Waiting for a free start place. Occupied by n-later, n-unlisted";
  const line = new Matrix(new Service(async () => Response.json({tag:"listing",sessions:[
    {...summary,start:{tag:"waiting",reason}},{...summary,session:"n-later",title:"Review changes"},
  ]})));
  const messages: Json[] = [];
  await line.connect(m=>messages.push(m));
  expect(messages.find(m=>m["type"]==="sessions")?.["sessions"]).toMatchObject([
    {resource_wait:"Waiting for a free start place. Occupied by Review changes, n-unlisted"},
    {id:"n-later"},
  ]);
  line.close();
});

for (const [provider, stale] of [["codex",false],["antigravity",false],["antigravity",true]] as const)
test("an opened busy picker only offers Steer on its own turn "+provider+" stale="+String(stale), async () => {
  const target = {worker_epoch:"w",turn_id:"live"};
  const busy = {...summary,provider,activity:"busy",...(provider==="antigravity"?{wrap:stale?{...target,turn_id:"other"}:target}:{})};
  let available = false;
  const gate = Promise.withResolvers<void>();
  const line = new Matrix(new Service(async (path,init)=>{
    if (path==="/v1/transcript") return Response.json({events:[],first:0,last:0});
    const q = parse(init.body);
    if (q["tag"]==="list") return Response.json({tag:"listing",sessions:[busy]});
    if (q["tag"]!=="history") throw Error("unexpected write");
    if (available) await gate.promise;
    return Response.json({...history,summary:available?{...busy,steer:{prompt:"p",target}}:busy});
  }));
  const events:Json[]=[];
  await line.connect(m=>events.push(m));
  await line.bootstrap(session);
  available=true;
  const read = line.delivery(session,"delivery-options",undefined,new Request("https://fixture.invalid"));
  gate.resolve();
  if (stale) {
    expect(await (await read).json()).toMatchObject({steer:false,target:busy.wrap,wrap_up_steering:true});
    expect(events.some(m=>m["type"]==="session_updated" && record(m["session"]) && m["session"]["supports_current_turn"]===true)).toBe(false);
    line.close();
    return;
  }
  expect(await (await read).json()).toMatchObject({steer:true,target});
  expect(events.findLast(m=>m["type"]==="session_updated")?.["session"]).toMatchObject({supports_current_turn:true});
  line.close();
});

test("an opened busy picker offers Wrap up though the list never names the turn", async () => {
  const wrap = {worker_epoch:"w",turn_id:"live"};
  const busy = {...summary,provider:"antigravity",activity:"busy"};
  const line = new Matrix(new Service(async (path,init)=>{
    if (path==="/v1/transcript") return Response.json({events:[],first:0,last:0});
    if (parse(init.body)["tag"]==="list") return Response.json({tag:"listing",sessions:[busy]});
    return Response.json({...history,summary:{...busy,wrap}});
  }));
  const events:Json[]=[];
  await line.connect(m=>events.push(m));
  await line.bootstrap(session);
  await line.refresh(new AbortController().signal);
  expect(events.findLast(m=>m["type"]==="sessions")?.["sessions"]).toMatchObject([{wrap_up_steering:true}]);
  const read = await line.delivery(session,"delivery-options",undefined,new Request("https://fixture.invalid"));
  expect(await read.json()).toMatchObject({steer:false,target:wrap,wrap_up_steering:true});
  line.close();
});

test("a recovery draft uses only its own Steer refusal, including after reload", async () => {
  const messages: Json[] = [];
  const row = {...summary,drafts:4};
  const line = new Matrix(new Service(async (_, init) => {
    const q = parse(init.body);
    if (q["tag"] === "list") return Response.json({tag:"listing",sessions:[row]});
    if (q["tag"] === "drafts") return Response.json({tag:"drafts",session,
      items:["a","b","c","d"].map(op=>({id:"recovery-"+op,revision:1,text:"same"}))});
    return Response.json({...history,summary:row,items:[{
      prompt:"earlier",text:"start",state:{tag:"ended",reason:"done"},steers:[
        {operation:"a",state:"not_delivered",text:"same"},
        {operation:"b",state:"unclear",text:"same"},
        {operation:"c",state:"not_delivered",text:"different"},
      ],
    }]});
  }));
  await line.connect(m=>messages.push(m),{drafts:true});
  await line.changed(session);
  const drafts=object(messages.findLast(m=>m["type"]==="sync_patch")?.["value"])["drafts"];
  if (!Array.isArray(drafts)) throw Error("missing drafts");
  expect(drafts.map(d=>object(d)["refusedSteer"])).toEqual(["a",undefined,undefined,undefined]);
  line.close();
});

test("a call that waits for a place is queued and names who holds it", async () => {
  const rule = ". An idle session gives its place after 1 hour of rest.";
  const reason = `Waiting for a free start place. Occupied by n-done${rule}`;
  const call = {id:"c-1",purpose:"review",state:"open",notice:"none"};
  let start: Json = {tag:"waiting",reason};
  const line = new Matrix(new Service(async () => Response.json({tag:"listing",sessions:[
    {...summary,calls:true},{...summary,session:"n-done",title:"First review"},
    {...summary,session:"n-wait",parent:session,call,created_ms:5,changed_ms:7,start},
  ]})));
  const read = async (): Promise<Json> => {
    await line.connect(() => undefined);
    const body = object(await (await line.calls({session})).json());
    const calls: unknown = body["calls"];
    return object(Array.isArray(calls) ? calls[0] : undefined);
  };
  expect(await read()).toMatchObject({state:"queued",waiting:{since_ms:7,reason:`Waiting for a free start place. Occupied by First review${rule}`}});
  start = {tag:"starting",attempt_id:"a",reason:"Starting."};
  const begun = await read();
  expect(begun["state"]).toBe("starting");
  expect(begun["waiting"]).toBeUndefined();
  start = {tag:"ready"};
  expect((await read())["state"]).toBe("running");
  Object.assign(call, {state:"failed",error:"launch_timeout"});
  expect(await read()).toMatchObject({state:"failed",error:{code:"launch_timeout"}});
  line.close();
});
