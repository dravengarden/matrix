import { asking } from "./wireFixtures.ts";
import { matcher, fieldAt, textBody, objects } from "./fixture/inspect.ts";
import { createHash } from "node:crypto";
import { expect } from "bun:test";
import { sleep, test } from "./fixture/time.ts";
import { record } from "../crates/service/contract.generated.ts";
import forms from "./fixture/forms.json";
import { Matrix } from "./line.ts";
import { SideQuestions } from "./side.ts";
import { Service } from "./service.ts";
import { shown, type Json } from "./wire.ts";

import { session, summary, listing, history, object, parse, stored, frame, update, page, client } from "./wireFixtures.ts";
test("a structured plan can clear the list, while malformed entries cannot replace it", () => {
  const project = (body: Json) => shown(session, frame(1, { event: "update", update: body }));
  const items = (entries: unknown) => ({ sessionUpdate: "plan_update", plan: { type: "items", planId: "p", entries } });
  const empty = { sessionUpdate: "plan", entries: [] };
  expect(project(items([]))).toEqual(project(empty));
  expect(project(items([{ content: 7 }]))).toEqual({ tag: "nothing" });
  const file = { sessionUpdate: "plan_update", plan: { type: "file", planId: "f", uri: "file:///fixture" } };
  expect(project(file)).toMatchObject({ envelope: { update: file } });
});

test("a fork question stays lookup-only across cuts and unrelated receipts", async () => {
  const operation = "review-fork";
  const calls: Json[] = [];
  const line = new Matrix(new Service(async (_, init) => {
    calls.push(parse(init.body));
    const n = calls.length;
    if (n === 1 || n === 3 || n === 5)
      return Response.json({ tag: "error", field: "operation", rule: "never accepted", value: "" }, { status: 422 });
    if (n === 2) throw new Error("cut");
    const item = { prompt: n === 4 ? "another-operation" : operation, text: n === 4 ? "other" : "edited", state: { tag: "ended", reason: "done" } };
    return Response.json({ tag: "lookup_result", operation, record: { ...history, items: [item] } });
  }), undefined, 1);
  expect(await line.reviewOutcome(session, operation)).toBe("confirmed");
  expect(calls).toEqual(Array.from({length:6},()=>({ tag: "lookup", session, operation })));
});

test("a reload during the busy pause may post the same operation, never an unknown one", async () => {
  const marks = new Map<string, string>();
  const calls: string[] = [];
  const first = Promise.withResolvers<void>();
  const open = async () => {
    const line = new Matrix(new Service(async (_, init) => {
      const req = parse(init.body);
      if (req["tag"] === "list") return Response.json(listing);
      calls.push(String(req["tag"]) + " " + String(req["operation"]));
      if (calls.length === 1) {
        first.resolve();
        return Response.json({ tag: "error", field: "session", value: session,
          rule: "not accepted: session busy, retry with the same operation ID" }, { status: 409 });
      }
      throw new Error("reply lost");
    }), { getItem: k => marks.get(k) ?? null, setItem: (k,v) => { marks.set(k,v); } }, 100, 100);
    await line.connect(() => {});
    return line;
  };
  const message = { type: "submit", session_id: session, cmid: "busy", text: "hello" };
  const one = await open();
  const posting = one.receive(message);
  await first.promise;
  await sleep(10);
  one.close();
  for (let i = 0; i < 2; i++) {
    const line = await open();
    await line.receive(message);
    line.close();
  }
  await posting;
  expect(calls).toEqual(["prompt busy", "prompt busy", "lookup busy"]);
});

test("claude_safety_tests: losing a side answer permits only a receipt read", async () => {
  const paths: string[] = [];
  const side = new SideQuestions(async (path) => {
    paths.push(path);
    if (path === "/v1/side") throw new Error("lost answer");
    return Response.json(paths.length === 1 ? { state: "ready", worker: "w" } :
      { state: "unclear", operation: "side", question: "Why?" });
  });
  // Even when the test endpoint offers side questions, it gets just one ask.
  side.reset(true, () => true);
  await side.probe(session, () => {});
  const events: Json[] = [];
  await side.ask(session, { request_id: "side", conversation_id: "c", question: "Why?" }, m => events.push(m));
  side.reset(false);
  expect(paths).toEqual(["/v1/side/read", "/v1/side", "/v1/side/read"]);
  expect(events[0]?.["event"]).toMatchObject({ kind: "error", message: matcher(expect.stringContaining("unknown")) });
});

test("command receipts distinguish No, change course, Stop and approval without changing the offered decision",async()=>{
  const ids=["allow_once","decline","cancel"];
  const request=shown(session,frame(1,{event:"permission_request",request_id:"r",tool_call:{title:"Run command?"},
    options:ids.map(optionId=>({optionId,kind:optionId==="allow_once"?"allow_once":"reject_once"}))}));
  if(request.tag!=="envelope" || request.envelope.kind!=="permission_request" || !Array.isArray(request.envelope.options))
    throw new Error("missing request");
  for(const [i,id] of [...ids,null].entries()){
    const result=shown(session,frame(2,{event:"permission_resolved",request_id:"r",option_id:id}));
    if(result.tag!=="envelope" || result.envelope.kind!=="permission_resolved") throw new Error("missing decision");
    const receipt=result.envelope.option_id;
    expect(receipt?.startsWith("reject")).toBe(id!=="allow_once");
    if(id===null)continue;
    const choice=textBody(fieldAt(request.envelope.options[i], "optionId"));
    expect(receipt).toBe(choice);
    const {sent,choose}=await asking("r",ids);
    await choose(choice);
    expect(sent.map(m=>m["option"])).toEqual([id]);
  }
  const unoffered=await asking("r",["allow_once"]);
  await unoffered.choose("reject and cancel");
  expect(unoffered.sent).toEqual([]);
});

test("only the matching completed child tool retires a question without a rejection", async () => {
  const ask = (id: string, child: string, tool: string) => ({
    event: "permission_request", request_id: id, options: [{ optionId: "decline", kind: "reject_once" }],
    tool_call: { title: "Run", toolCallId: tool, _cowboy: { subagent: { sessionId: child } } },
  });
  const closed = (id: string, option: string | null = null) => ({
    event: "permission_resolved", request_id: id, option_id: option,
  });
  const done = { event: "update", update: {
    sessionUpdate: "cowboy_subagent", sessionId: "child",
    activity: [{ kind: "tool", id: "t", title: "Run", status: "completed" }],
  } };
  const events = [
    frame(1, ask("ran", "child", "t")), frame(2, ask("other", "sibling", "t")),
    frame(3, ask("stopped", "child", "other")), frame(4, done),
    frame(5, closed("ran")), frame(6, closed("other")), frame(7, closed("stopped")),
    frame(8, ask("ran", "child", "t")), frame(9, closed("ran")),
    frame(10, ask("old", "child", "t")), frame(11, done, session, "two"), frame(12, closed("old")),
    frame(13, ask("decision", "child", "t")), frame(14, done), frame(15, closed("decision", "decline")),
  ];
  const updates: Json[] = [];
  let last = 3;
  const live = client(body => {
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "history") return history;
    return page(events.slice(Number(body["after"] ?? 0), last), last);
  });
  await live.connect(message => updates.push(message));
  await live.bootstrap(session);
  for (last of [4, 5]) await live.changed(session);
  expect(updates.filter(m => m["type"] === "event").at(-1)?.["envelope"])
    .toMatchObject({ kind: "permission_resolved", request_id: "ran", option_id: "child tool completed" });
  live.close();

  const read = (split: number) => client(body => {
    if (body["tag"] === "history") return history;
    return page(body["before"] === split + 1 ? events.slice(0, split) : events.slice(split), events.length);
  });
  for (const split of [0, 3, 4]) {
    const previous = await read(split).older(session, 16);
    const rows = previous["events"];
    if (!Array.isArray(rows)) throw new Error("missing events");
    expect(rows.map(object).filter(e => e["kind"] === "permission_resolved").map(e => e["option_id"]))
      .toEqual(["child tool completed", ...Array<string>(4).fill("rejected (cancelled)"), "reject once"]);
  }
});

test("the desktop's exact form decline id survives projection across pages", async () => {
  const request = forms[0]?.request;
  if (request == null) throw new Error("missing recorded request");
  const line = client(body => page(body["before"] === 2 ? [frame(1, request)] :
    [frame(2, { event: "permission_resolved", request_id: request.request_id, option_id: "decline" })], 2));
  expect((await line.older(session, 3))["events"]).toMatchObject([{ kind: "permission_resolved", option_id: "decline" }]);
});

test("legacy posted entries are looked up and stale waiting entries stay with the person", async () => {
  for (const saved of ["1", "2", "waiting:" + "a".repeat(24)]) {
    const sent: unknown[] = [];
    const messages:Json[]=[];
    const line=new Matrix(new Service(async (_,init)=>{
      const q=parse(init.body);
      if(q["tag"]==="list") return Response.json(listing);
      if(q["tag"]==="history") return Response.json(history);
      sent.push(textBody(q["tag"]));
      return Response.json({tag:"error",field:"operation",rule:"never accepted",value:""},{status:409});
    }),{getItem:()=>saved,setItem:()=>{throw new Error("relabelled");}});
    line.ledger=()=>"b".repeat(24);
    await line.connect(m=>messages.push(m));
    await line.receive({type:"submit",session_id:session,cmid:"old",text:"original"});
    line.close();
    expect(sent).toEqual(saved.startsWith("waiting:")?[]:["lookup"]);
    expect(messages.some(m=>m["outcome"]==="rejected")).toBe(false);
    if(saved.startsWith("waiting:"))expect(JSON.stringify(messages)).toContain("restored");
  }
});

test("activity requires a project even with an available worker and respects a refusal for that attempt", async () => {
  const row = (attempt_id: string, project?: string) => ({
    ...summary, project, worker: { state: "available", attempt_id },
  });
  let current = row("first");
  const line = client(() => ({ tag: "listing", sessions: [current] }));
  await line.connect(() => {});
  expect(line.hasWorker(session)).toBe(false);
  current = row("second", "demo");
  await line.connect(() => {});
  expect(line.hasWorker(session)).toBe(true);
  const read = line.activityRead(session, async () => new Response(null, { status: 403 }));
  expect((await read("/v1/activity", {})).status).toBe(403);
  expect(line.hasWorker(session)).toBe(false);
  current = row("third", "demo");
  await line.connect(() => {});
  await read("/v1/activity", {});
  expect(line.hasWorker(session)).toBe(true);
});

test("a conversation without a worker is not read for tasks again and again, until a worker comes", async () => {
  const row = { ...summary, project: "demo" };
  let worker: Json | undefined;
  const line = new Matrix(new Service(async (_, init) => Response.json(
    parse(init.body)["tag"] === "list" ? { ...listing, sessions: [row] }
      : { ...history, summary: { ...row, worker }, queue: { prompts: [] } },
  )));
  let asked = 0;
  await line.connect((message) => {
    if (message["type"] !== "session_tasks_updated") return;
    asked++;
    // What the page does with it: it reads the list, and that read ends here.
    line.expireTasks(session);
  });
  await line.changed(session);
  line.expireTasks(session);
  await sleep(60_000);
  expect(asked).toBe(0);
  worker = { state: "available", attempt_id: "first" };
  await line.changed(session);
  await sleep(4001);
  expect(asked).toBe(1);
  await sleep(4001);
  expect(asked).toBe(2);
  worker = undefined;
  await line.changed(session);
  await sleep(60_000);
  expect(asked).toBeLessThanOrEqual(3);
  line.close();
});

for (const status of [403, 503, 200]) {
  test("a list without worker detail preserves activity pauses and idle Machines after " + status, async () => {
    const row = { ...summary, project: "demo" };
    const worker = { state: "available", attempt_id: "first" };
    const line = new Matrix(new Service(async (_, init) => Response.json(
      parse(init.body)["tag"] === "list" ? { ...listing, sessions: [row] }
        : { ...history, summary: { ...row, worker }, queue: { prompts: [] } },
    )));
    await line.connect(() => {});
    await line.changed(session);
    let machines = 0;
    line.refreshMachines = () => { machines++; };
    let reads = 0;
    const poll = () => line.activityRead(session, async () => {
      reads++;
      return new Response(null, { status });
    })("/v1/activity", {});
    await poll();
    for (let i = 0; i < 3; i++) {
      await line.refresh(new AbortController().signal);
      await line.changed(session);
      await poll();
    }
    expect(reads).toBe(status === 200 ? 4 : 1);
    expect(machines).toBe(0);
    worker.attempt_id = "second";
    await line.changed(session);
    expect(machines).toBe(1);
    await poll();
    expect(reads).toBe(status === 200 ? 5 : 2);
    line.close();
  });
}

test("the page hears that the service answers before the open conversations are read", async () => {
  let row: Json = summary;
  let cut = false;
  const line = new Matrix(new Service(async (path, init) => {
    if (path === "/v1/transcript") {
      if (cut) return new Promise<Response>(() => {});
      return Response.json({ events: [], first: 0, last: 0 });
    }
    return Response.json(parse(init.body)["tag"] === "list" ? { ...listing, sessions: [row] } : { ...history, summary: row });
  }));
  const seen: unknown[] = [];
  await line.connect((message) => { seen.push(message["type"]); });
  await line.bootstrap(session);
  row = { ...summary, last: 4, changed_ms: 9 };
  cut = true;
  seen.length = 0;
  const answered = Promise.withResolvers<void>();
  line.refresh(new AbortController().signal, answered.resolve).catch(() => undefined);
  await answered.promise;
  expect(seen).toContain("sessions");
  line.close();
});

test("an accepted text stays with the page until the conversation shows it", async () => {
  for (const state of [{ tag: "sending", attempt_id: "a" }, { tag: "waiting", reason: { tag: "queued" } }]) {
    const events: unknown[] = [];
    const items = [{ prompt: "op", text: "body", state }];
    const line = new Matrix(new Service(async (path, init) => {
      if (path === "/v1/transcript")
        return Response.json({ events: events.slice(Number(parse(init.body)["after"] ?? 0)), first: Math.min(1, events.length), last: events.length });
      const body = parse(init.body);
      if (body["tag"] === "list") return Response.json(listing);
      if (body["tag"] === "history") return Response.json({ ...history, items });
      return Response.json({ tag: "accepted", operation: "op", session });
    }), { getItem: () => null, setItem: () => undefined });
    const order: string[] = [];
    await line.connect((message) => {
      const envelope = message["envelope"];
      if (record(envelope) && envelope["cmid"] === "op") order.push("shown");
      if (String(message["state"]).startsWith("queue:")) {
        const value = message["value"];
        if (record(value) && value["saving"] === true) {
          expect(message["confirmed"]).toEqual([]);
          order.push("saving");
        } else {
          order.push(JSON.stringify(message["confirmed"]) === '["op"]' ? "confirmed" : "open");
        }
      }
    });
    await line.bootstrap(session);
    order.length = 0;
    await line.receive({ type: "submit", session_id: session, cmid: "op", text: "body" });
    // A row in the queue is on the screen already.
    expect(order).toEqual(["saving", state.tag === "sending" ? "open" : "confirmed"]);
    if (state.tag === "sending") {
      events.push({ ...frame(1, { event: "update", update: { sessionUpdate: "user_message_chunk",
        content: { type: "text", text: "body" } } }), prompt: "op" });
      await line.changed(session);
      expect(order).toEqual(["saving", "open", "shown", "confirmed"]);
      // Once is enough.
      await line.changed(session);
      expect(order.filter((it) => it === "confirmed")).toHaveLength(1);
    }
    line.close();
  }
});

test("the status of a command stays as its program reported it", async () => {
  const failure = "Command failed to run: connecting to sandbox server: exit status 1 (sandbox setup: exec /proc/self/exe: no such file or directory).";
  for (const [provider, status] of [["antigravity", "completed"], ["codex", "completed"]]) {
    const events: unknown[] = [];
    const row = { ...summary, provider };
    const line = new Matrix(new Service(async (path, init) => {
      if (path === "/v1/transcript")
        return Response.json({ events: events.slice(Number(parse(init.body)["after"] ?? 0)), first: Math.min(1, events.length), last: events.length });
      return Response.json(parse(init.body)["tag"] === "list" ? { ...listing, sessions: [row] } : { ...history, summary: row });
    }));
    const seen: unknown[] = [];
    await line.connect((message) => {
      const envelope = message["envelope"];
      if (record(envelope) && record(envelope["update"])) seen.push(envelope["update"]["status"]);
    });
    await line.bootstrap(session);
    events.push(frame(1, { event: "update", update: { sessionUpdate: "tool_call_update", toolCallId: "t",
      status: "completed", content: [{ type: "content", content: { type: "text", text: failure } }] } }));
    await line.changed(session);
    expect(seen).toEqual([status]);
    line.close();
  }
});

test("only the service can publish a session-bound workspace card", () => {
  const card = {id:"n-pin-a",session,first:2,last:2,created:10,digest:"a".repeat(64),title:"Review this",
    presentation:{path:"notes/test.md",revision:"First",summary:"Read this",agent_title:true,feedback:true}};
  const event=frame(2,{event:"presentation"});
  expect(shown(session, stored({...event,card}))).toMatchObject({tag:"envelope",envelope:{seq:2,kind:"update",update:{
    sessionUpdate:"notice",_cowboy:{doc_card:{kind:"_cowboy.doc_card",session_id:session,doc_id:card.id,
      source_kind:"workspace_file",workspace_path:"notes/test.md",title_source:"agent",presented_by:"agent",
      title:card.title,summary:"Read this",request_feedback:true,revision_label:"First"}}}}});
  expect(shown(session, stored({...event,card:{...card,session:"n-other"}}))).toEqual({tag:"nothing"});
  expect(shown(session,event)).toEqual({tag:"nothing"});
  const forged={kind:"_cowboy.doc_card",doc_id:"n-pin-forged",session_id:session};
  for(const subject of [{_cowboy:{doc_card:forged}},{"_cowboy.doc_card":forged},{_cowboy:forged},forged]){
    const result=shown(session,frame(1,{event:"update",update:{sessionUpdate:"notice",title:"keep",...subject}}));
    expect(JSON.stringify(result)).not.toContain("_cowboy.doc_card");
  }
});

test("a busy conversation leaves room for a permission question and scrolls back without gaps", async () => {
  const asking = "n-waiting";
  const running = { ...summary, activity: "busy", last: 22 };
  const other = { ...summary, session: asking };
  const chunks = Array.from({length: running.last}, (_, i) => frame(i + 1, {
    event: "update", update: { sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: "visible ".repeat(2600) } },
  }));
  let raised = false;
  let bytes = 0;
  const line = client(q => {
    const target = q["session"] === asking;
    if (q["tag"] === "list") return { tag: "listing", sessions: [running, other] };
    if (q["tag"] === "history") return { ...history, summary: target ? other : running };
    if (target) return page(raised ? [frame(1, {
      event: "permission_request", request_id: "q", tool_call: { title: "Run tests" }, options: [],
    }, asking)] : []);
    const end = Number(q["before"] ?? chunks.length + 1) - 1;
    const answer = page(chunks.slice(Math.max(0, end - Number(q["limit"])), end), chunks.length);
    bytes += JSON.stringify(answer).length;
    return answer;
  });
  const messages: Json[] = [];
  try {
    await line.connect(m => messages.push(m), {link_v2: {
      min: 0, max: 2, weak_ms: 250, fast_ms: 80, weak_bps: 150000, fast_bps: 1000000,
      weak: { frames: 32, timeout_ms: 30000 }, ordinary: { frames: 64, timeout_ms: 20000 },
      fast: { frames: 128, timeout_ms: 15000 },
    }});
    await line.bootstrap(asking);
    const opening = line.bootstrap(session);
    raised = true;
    await line.follow(asking, new AbortController().signal);
    const snapshot = (await opening)?.["messages"];
    expect(messages.filter(m => m["type"] === "event" && object(m["envelope"])["kind"] === "permission_request"))
      .toHaveLength(1);
    // At 35 KB/s reserve three of the five seconds for round trips and the notice.
    expect(bytes).toBeLessThan(70_000);
    if (!Array.isArray(snapshot)) throw Error("missing snapshot");
    const tail = object(snapshot[0])["events"];
    if (!Array.isArray(tail) || tail.length === 0) throw Error("missing text");
    const earlier = (await line.older(session, Number(object(tail[0])["seq"])))["events"];
    if (!Array.isArray(earlier)) throw Error("missing history");
    expect([...objects(earlier), ...objects(tail)].map(e => object(e)["seq"])).toEqual(chunks.map(c => c.position));
  } finally {
    line.close();
  }
});

test("opening follows an active permission before the saved tail", async () => {
  const line = client(body => {
    if (body["tag"] === "history") return {...history,items:[{prompt:"op",text:"question",
      state:{tag:"running",approval:{tag:"approval",epoch:2,sequence:4,request:"q",question:"ask",options:["yes"]}}}]};
    if (body["before"] === 2) return page([frame(1,{event:"permission_request",request_id:"q",
      tool_call:{toolCallId:"a"},options:[{optionId:"yes"}]})],2);
    return page([frame(2,update)],2);
  });
  const result = await line.bootstrap(session,undefined,undefined,true);
  const snapshot = (objects(result?.["messages"]))[0];
  expect(snapshot?.["events"]).toMatchObject([{kind:"permission_request",request_id:"q"},{seq:2}]);
});

test("tail overlap restores exactly one copy and cannot cross sign-in or ledger", async () => {
  const old = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  const entries = new Map<string,string>();
  Object.defineProperty(globalThis,"sessionStorage",{ configurable:true,value:{
    getItem:(k:string)=>entries.get(k),setItem:(k:string,v:string)=>entries.set(k,v),
    removeItem:(k:string)=>entries.delete(k),
  }});
  try {
    let owner = "one";
    const events = [frame(1,update),frame(2,update)];
    const hints: (string|null)[] = [];
    const service = new Service(async (_,init) => {
      hints.push(new Headers(init.headers).get("matrix-tail"));
      if (hints.length === 2) return Response.json({...page([events[1]],2),reuse:1});
      if (hints.length === 3) return Response.json({...page([],2),reuse:3});
      return Response.json(page(events.slice(0,1)));
    },undefined,undefined,undefined,undefined,undefined,()=>owner);
    await service.transcript(session,{});
    expect((await service.transcript(session,{})).events).toEqual(events);
    await expect(service.transcript(session,{})).rejects.toThrow();
    owner = "two";
    await service.transcript(session,{});
    expect(hints[0]).toBeNull();
    expect(hints[1]).toBe("1-1:"+createHash("sha256").update(JSON.stringify(events.slice(0,1))).digest("hex"));
    expect(hints[3]).toBeNull();
  } finally {
    if (old != null) Object.defineProperty(globalThis,"sessionStorage",old);
    else Reflect.deleteProperty(globalThis,"sessionStorage");
  }
});

test("only confirmed attachments count while a prompt waits, and a refusal clears progress", async () => {
  const other = Promise.withResolvers<void>();
  const seen: unknown[] = [];
  const line: Matrix = new Matrix(
    new Service(async (path, init) => {
      if (init.method !== "PUT") return Response.json(listing);
      const files = line.uploadProgress(session, "photos");
      seen.push({ done: files?.filter(row => row.state === "confirmed").length, total: files?.length });
      // Hold the other lane while the first gets a receipt and starts the last file.
      if (seen.length === 2) await other.promise;
      else if (seen.length === 3) {
        other.resolve();
        return new Response(null, { status: 413 });
      }
      return Response.json({ digest: path.split("/").at(-1), bytes: 1, media: "image/png" });
    }),
  );
  await line.connect(() => {}, { uploads: true });
  await line.receive({
    type: "submit", session_id: session, cmid: "photos", text: "look",
    content: ["YQ==", "Yg==", "Yw=="].map(data => ({ type: "image", data, mimeType: "image/png" })),
  });
  expect(seen).toEqual([{ done: 0, total: 3 }, { done: 0, total: 3 }, { done: 1, total: 3 }]);
  expect(line.uploadProgress(session, "photos")).toBeUndefined();
  line.close();
});
