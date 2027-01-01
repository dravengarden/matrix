import { fieldAt, readObject, textBody, objectValue, objects } from "./fixture/inspect.ts";
import { isTruthy } from "./truth.ts";
import { test, expect } from "bun:test";
import { SessionTools } from "./sessionTools.ts";
import type { Call } from "./service.ts";

test("session calls require a fresh owner revision and never retry a lost write", async () => {
  const tools = new SessionTools();
  const session = "n-1";
  let writes = 0, base = 3;
  const call:Call = async (path,init) => {
    if (path==="/v1/projects") return Response.json({settings_agents:true,agent_catalog:{open:2,enabled:true,policies:[{provider:"codex",revision:base}]}});
    expect(path).toBe("/v1/session-tools");
    if(textBody(init.body).includes('"change"')) {
      writes++;
      expect(readObject(init.body)).toMatchObject({session,change:{session,provider:"codex",base:3,revision:0,rules:{enabled:false}}});
      throw Error("lost");
    }
    return Response.json({session,provider:"codex",revision:0,base:3});
  };
  const request=(body?:unknown)=>tools.answer(new Request("https://fixture.invalid",isTruthy(body)?{method:"PUT",body:JSON.stringify(body)}:{}),session,call);
  const off={schema:1,calls:{enabled:false}};
  expect((await request(off)).status).toBe(409);
  expect((await request()).ok).toBe(true);
  expect((await request({schema:1,memory:{tools:true}})).status).toBe(409);
  expect((await request(off)).status).toBe(503);
  base++;
  expect((await request()).status).toBe(409);
  expect(writes).toBe(1);
});

test("a refused choice names its reason and leads to the fresh sign-in only when that is missing", async () => {
  const asked: Array<{ title: string; text: string }> = [];
  const went: string[] = [];
  let press = false;
  const before = { ask: globalThis.matrixAsk, window: globalThis.window };
  globalThis.matrixAsk = async (question) => { asked.push(question); return press; };
  Object.defineProperty(globalThis, "window", { configurable: true, value: { location: { assign: (to: string) => went.push(to) } } });
  try {
    const tools = new SessionTools();
    const session = "n-1";
    let refusal = () => new Response("recent sign-in required", { status: 428 });
    let writes = 0;
    const call: Call = async (path, init) => {
      if (path === "/v1/projects") return Response.json({ settings_agents: true, session_tiers: true,
        agent_catalog: { open: 2, enabled: true, policies: [{ provider: "codex", revision: 0 }] } });
      if (textBody(init.body).includes('"change"')) { writes++; return refusal(); }
      return Response.json({ session, provider: "codex", revision: 0, base: 0 });
    };
    // The page shows the text of a request that threw, and only the status of one that answered.
    const url = "https://fixture.invalid/api/sessions/n-1/tools";
    const save = () => tools.answer(new Request(url, { method: "PUT", body: JSON.stringify({ schema: 1, calls: {
      targets: [{ agent: "antigravity", preset: "gemini-helium-high" }] } }) }), session, call)
      .then((reply) => reply.status, (e: Error) => e.message);
    expect((await tools.answer(new Request(url), session, call)).ok).toBe(true);
    expect(await save()).toBe("Tools were not saved. This choice needs a sign-in from the last five minutes. Sign in again, then choose it again.");
    expect(asked).toHaveLength(1);
    expect(asked[0]?.title).toBe("Verify with Cardea");
    expect(went).toEqual([]);
    press = true;
    await save();
    await Promise.resolve();
    expect(went).toEqual(["/auth/sign-in"]);
    refusal = () => new Response("stale settings", { status: 409 });
    expect(await save()).toBe("Tools were not saved. They were changed elsewhere. Open these settings again.");
    refusal = () => new Response("<private>", { status: 409 });
    expect(await save()).toBe("Tools were not saved. Open these settings again and check them.");
    expect(asked).toHaveLength(2);
    expect(writes).toBe(4);
  } finally {
    globalThis.matrixAsk = before.ask;
    Object.defineProperty(globalThis, "window", { configurable: true, value: before.window });
  }
});

test("both call targets offer low effort and preserve the owner's exact choice", async () => {
  const session = "n-1";
  const tools = new SessionTools();
  const targets = [{agent:"antigravity",preset:"gemini-helium-low"},{agent:"codex",preset:"luna-6-low"}];
  const call: Call = async (path, init) => {
    if (path === "/v1/projects") return Response.json({settings_agents:true,session_tiers:true,
      agent_catalog:{open:2,enabled:true,policies:targets.map(t=>({provider:t.agent,revision:0}))}});
    const change = readObject(init.body)["change"];
    return Response.json({session,provider:"codex",base:0,revision:isTruthy(change)?1:0,rules:change == null ? undefined : objectValue(change)["rules"]});
  };
  const url = "https://fixture.invalid/tools";
  const catalog = objects(fieldAt(await (await tools.answer(new Request(url), session, call)).json(),"catalog","call_targets"));
  expect(fieldAt(objects(fieldAt(catalog,0,"presets")).find(p=>p["is_default"]===true), "id")).toBe("gemini-neon-high");
  for (const {agent,preset} of targets) {
    const option: unknown = objects(fieldAt(catalog.find(t=>t["agent"]===agent), "presets")).find(p=>p["id"]===preset);
    expect(fieldAt(option, "values")).toEqual(agent==="codex" ? {model:"gpt-6-luna",reasoning_effort:"low"} : {model:"gemini-helium",thought_level:"low"});
  }
  const result = await tools.answer(new Request(url,{method:"PUT",body:JSON.stringify({schema:1,calls:{targets}})}),session,call);
  expect(fieldAt(await result.json(), "override", "calls", "targets")).toEqual(targets);
});

test("a session saves only local choices and keeps them when the global model changes",async()=>{
  const tools=new SessionTools();
  const pinned="astra-6-3-medium";
  let globalPin=pinned;
  let saved:unknown;
  let revision=0;
  const call:Call=async (path,init)=>{
    if(path==="/v1/projects")return Response.json({settings_agents:true,session_tiers:true,
      agent_catalog:{open:2,enabled:true,policies:[{provider:"codex",revision:1,settings:{
        enabled:true,targets:["codex","antigravity"],preferred:"auto",concurrent:1,per_turn:4,codex_preset:globalPin,
      }},{provider:"antigravity",revision:0}]}});
    const change=readObject(init.body)["change"];
    if(isTruthy(change)){saved=objectValue(change)["rules"]; revision++;}
    return Response.json({session:"n-1",provider:"codex",base:1,revision,rules:saved});
  };
  const load=async (targets?:unknown[]): Promise<unknown> => (await tools.answer(new Request("https://fixture.invalid/tools",
    targets != null?{method:"PUT",body:JSON.stringify({schema:1,calls:{targets}})}:{}),"n-1",call)).json();
  const view: unknown=await load();
  expect(fieldAt(view, "effective", "calls", "targets")).toEqual(fieldAt(view, "defaults", "calls", "targets"));
  const keep=objects(fieldAt(view, "effective", "calls", "targets")).filter(t=>t["agent"]==="codex");
  await load(keep);
  expect(saved).toEqual({targets:["codex"]});
  globalPin="luna-6-low";
  expect(fieldAt(await load(), "effective", "calls", "targets")).toEqual([{agent:"codex"}]);
  const chosen=[{agent:"codex",preset:pinned}];
  const result: unknown=await load(chosen);
  expect(fieldAt(result, "effective", "calls", "targets")).toEqual(chosen);
  expect(objects(fieldAt(result, "catalog", "call_targets", 0, "presets")).map(p=>p["id"])).toContain(pinned);
  expect(saved).toEqual({targets:["codex"],codex_preset:pinned});
});
