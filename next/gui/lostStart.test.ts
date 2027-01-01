import { readObject, objects } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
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
    await line.connect(m => { if (m["type"] === "sessions") shown.push(...objects(m["sessions"])); },{session_reload:true});
    expect(shown.at(-1)).toMatchObject({next_start,resource_wait,resource_wait_action:"reload"});
    line.close();
  }
});

test("a worker that came after the failed start is named and can be ended", async () => {
  const attempt = "a".repeat(64), start = {tag:"refused",reason:"No worker started."};
  const issue = {state:"held",input_id:"worker:late:"+attempt,reason:"A worker started after all. It got no message."};
  const previous = globalThis.matrixLaunchAsk;
  const labels: string[] = [];
  globalThis.matrixLaunchAsk = async q => { labels.push(q.confirm); return true; };
  try {
    for (const provider of ["codex","antigravity"]) {
      let row: Json = {...summary,provider,queued:1,start,issue,worker:{state:"available",attempt_id:attempt}};
      const ok = (tag: string) => (q: Json) => Response.json({tag,session:SESSION,operation:q["operation"]});
      const {it,asked} = service([ok("accepted"),ok("accepted"),ok("accepted")],()=>row,
        [{prompt:"saved",text:"Only once",state:{tag:"waiting",reason:{tag:"unavailable",reason:start.reason}}}]);
      const shown: Json[] = [];
      const line = new Matrix(it);
      const refresh = () => line.connect(m => { if (m["type"] === "sessions") shown.push(...objects(m["sessions"])); },{session_reload:true});
      await refresh();
      expect(shown.at(-1)).toMatchObject({resource_wait_action:"reload",resource_wait:issue.reason+"\nChoose Reload to review End."});
      expect(shown.at(-1)?.["next_start"]).toBeUndefined();
      // A message waits for the same decision.
      await line.receive({type:"submit",session_id:SESSION,cmid:"late-"+provider,text:"Go on",content:[]});
      expect(asked.map(q=>q["tag"])).toEqual(["prompt"]);
      expect((await line.reload(SESSION,"POST",false)).status).toBe(202);
      expect(labels.at(-1)).toBe("End");
      expect(asked.at(-1)).toMatchObject({tag:"end_worker",attempt_id:attempt});
      row = {...summary,provider,queued:1,start,worker:{state:"ended",attempt_id:attempt}};
      await refresh();
      expect(shown.at(-1)).toMatchObject({next_start:"failed"});
      expect((await line.reload(SESSION,"POST",false)).status).toBe(202);
      expect(asked.at(-1)).toMatchObject({tag:"resume"});
      line.close();
    }
  } finally { globalThis.matrixLaunchAsk = previous; }
});

test("a message to a session whose start failed starts it, once", async () => {
  const ok = (tag: string) => (q: Json) => Response.json({tag,session:SESSION,operation:q["operation"]});
  for (const [provider, start, paused, tags] of [
    ["codex", {tag:"refused",reason:"Machine full"}, false, ["prompt","resume"]],
    ["antigravity", {tag:"refused",reason:"Machine full"}, false, ["prompt","resume"]],
    // The service still shows their waiting prompt as a draft.
    ["claude", {tag:"refused",reason:"Machine full"}, false, ["prompt"]],
    ["grok", {tag:"refused",reason:"Machine full"}, false, ["prompt"]],
    ["codex", {tag:"refused",reason:"Machine full"}, true, ["prompt"]],
    ["codex", {tag:"unknown",attempt_id:"a".repeat(64),link:"/"}, false, ["prompt"]],
    ["codex", {tag:"ready"}, false, ["prompt"]],
  ] as const) {
    const {it,asked} = service([ok("accepted"),ok("stored")],()=>({...summary,provider,start,queued:1,...(paused ? {paused} : {})}));
    const line = new Matrix(it);
    await line.connect(()=>undefined,{session_reload:true});
    await line.receive({type:"submit",session_id:SESSION,cmid:"next-"+provider+start.tag+String(paused),text:"Go on",content:[]});
    expect(asked.map(q=>q["tag"])).toEqual([...tags]);
    line.close();
  }
});
