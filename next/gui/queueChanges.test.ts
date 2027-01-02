import { kept } from "./queueFixtures.ts";
import { matcher, readObject } from "./fixture/inspect.ts";
import { expect } from "bun:test";
import { sleep, test } from "./fixture/time.ts";
import { decodeEntry, record, Refusal } from "../crates/service/contract.generated.ts";
import { waitingReason } from "./lineShared.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

import { session, summary, waiting, open, accept, three } from "./queueFixtures.ts";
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
      const q: unknown = readObject(init.body);
      if (!record(q)) throw new Error("expected command");
      if (path === "/v1/queue/lease") {
        editing = q["action"] === "release" ? undefined : q["editing"];
        return new Response(null, { status: 204 });
      }
      const page = { tag: "record", summary, items: [item], queue: { prompts: ["a"], editing } };
      switch (q["tag"]) {
        case "list": return Response.json({ tag: "listing", sessions: [summary] });
        case "history":
          if (cuts > 0 && writes.length > 0) {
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
      if (receipts.length > 0) expect(receipts[0]).toMatchObject({ value: { queue: [{ id: "a", text: "saved" }] } });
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
    const q: unknown = readObject(init.body);
    if (!record(q)) throw new Error("object");
    if (q["tag"] === "list") return Response.json({ tag: "listing", sessions: [summary] });
    if (q["tag"] === "history") return Response.json({ tag: "record", summary: { ...summary, drafts: 2 }, items: [] });
    return Response.json({ tag: "drafts", session, items: [
      { id: "d", revision: 2, text: "body", schedule, missed_in_trash: true },
    ] });
  }));
  await line.connect(m => messages.push(m), { drafts: true });
  const bootstrap = await line.bootstrap(session);
  expect(bootstrap).toMatchObject({ messages: matcher(expect.arrayContaining([
    { type: "error", message: "Scheduled draft not sent. Its time passed in Trash. Check Drafts." },
  ])) });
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

for (const who of ["a person", "an agent"]) test(`completed queue withdrawals by ${who} leave no live wait but preserve drafts and other warnings`,async()=>{
  const removed = `Removed from the queue by ${who}.`;
  const moved = `Moved to drafts by ${who}.`;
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
    if(extra.length === 0) expect(wait).toBeUndefined();
    else expect(wait).toBe(extra[0]?.["prompt"]==="other" ? "Removed." :
      "Delivery unconfirmed. Check before sending again. text unknown");
    expect(messages.findLast(m=>m["type"]==="sync_patch")?.["value"]).toMatchObject({
      drafts:matcher(expect.arrayContaining([expect.objectContaining({id:"a",kept_reason:removed})]))
    });
  }
});

for (const who of ["a person", "an agent"]) test(`only the cleanup of a history copy withdrawn by ${who} is stale`, async () => {
  const removed = { ...kept("a"), state: { tag: "kept", reason: `Removed from the queue by ${who}.` } };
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
      { type: "command_result", outcome: "rejected", cmid, message: matcher(expect.stringContaining("uploads are off")) },
      { type: "error", session_id: session, message: matcher(expect.stringContaining("uploads are off")) },
    ]);
  }
  expect(sent).toEqual([]);
});

test("a denied upload cannot disprove a draft save whose response was lost", async () => {
  let saves = 0;
  const out: Json[] = [];
  const line = new Matrix(new Service(async (path, init) => {
    if (path.startsWith("/v1/uploads/")) return (saves !== 0 && !Number.isNaN(saves)) ? new Response(null, { status: 403 }) :
      Response.json({ digest: path.split("/").at(-1), bytes: 3, media: "text/plain" });
    const q: unknown = readObject(init.body);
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
    history.summary = { ...summary, paused: true };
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
    const command: unknown = readObject(init.body);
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
  await sleep(200);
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

test("waiting notices are named as such, can be removed, and never pass as the owner's",async()=>{
  const {line,sent,messages,ready}=open([waiting("own"),
    waiting("notice:c-1",{text:'Call c-1 (Look) ended: finished. Read it with calls.result.',origin:{call:"c-1",child:"n-child"}}),
    waiting("notice:w-1",{text:"[Matrix] Session n-b (Build) finished the turn for your message agent-1: EndTurn."})],
    {prompts:["own","notice:c-1","notice:w-1"]},accept);
  await ready;
  expect(messages.findLast(m=>m["type"]==="sync_patch")?.["value"]).toMatchObject({
    queue:[{id:"own",cmid:"own",origin:{kind:"owner"}},
      {id:"notice:c-1",cmid:"call-notice:c-1",text:"[Matrix] Managed call c-1 (Look) finished: completed. Read it with calls.result.",origin:{kind:"cowboy",source:"managed_call"}},
      {id:"notice:w-1",cmid:"session-notice:w-1",origin:{kind:"cowboy",source:"session_notice"}}],
  });
  await line.receive({type:"edit_queued",session_id:session,cmid:"c-edit",id:"notice:w-1",text:"mine",content:[]});
  expect(sent).toEqual([]);
  await line.receive({type:"remove_queued",session_id:session,cmid:"c-drop",id:"notice:w-1"});
  expect(sent).toMatchObject([{tag:"withdraw",prompt:"notice:w-1"}]);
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
  await sleep(200);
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
  await sleep(160);
  expect(latest()).toHaveProperty("resource_wait",expect.stringContaining("Delivery unconfirmed"));
  line.close();
});

test("switching while drafts load leaves the saved edit receipt for the next queue", async () => {
  const cancel = new AbortController();
  let saved = false;
  let cuts = 2;
  const line = new Matrix(new Service(async (path, init) => {
    if (path === "/v1/transcript") return Response.json({ events: [], first: 0, last: 0 });
    const q: unknown = readObject(init.body);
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
    expect(next).toMatchObject({messages: matcher(expect.arrayContaining([expect.objectContaining({
      state: "queue:" + session, confirmed: ["edit-one"],
    })]))});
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
    const q: unknown = readObject(init.body);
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
test("a notice that somebody took out of the queue leaves nothing behind",()=>{
  const call='Call c-1 (Look) ended: finished. Read it with calls.result.';
  const watch="[Matrix] Session n-b (Build) finished the turn for your message agent-1: EndTurn.";
  const said=(id:string,text:string,reason:string,more={})=>{
    const entry=decodeEntry({...waiting(id,{text,...more}),state:{tag:"kept",reason}});
    if(entry instanceof Refusal)throw new Error(entry.field);
    return waitingReason(entry);
  };
  for(const reason of ["Removed from the queue by a person.","Removed from the queue by an agent.","Moved to drafts by a person.","Moved to drafts by an agent."]){
    expect(said("notice:c-1",call,reason,{origin:{call:"c-1",child:"n-child"}})).toEqual([]);
    expect(said("notice:w-1",watch,reason)).toEqual([]);
  }
  // One that was lost on its way is still told.
  expect(said("notice:w-1",watch,"The worker did not send this prompt.")).toEqual(["Session notice retained. The worker did not send this prompt. "+watch]);
});
