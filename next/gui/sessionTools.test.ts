import { test, expect } from "bun:test";
import { SessionTools } from "./sessionTools.ts";
import type { Call } from "./service.ts";

// The original page's calls; loaded by name, as they have their own compiler rules.
const original = "../../web/src/agentTools.ts";
const { fetchSessionTools, saveSessionTools }: {
  fetchSessionTools: (session: string) => Promise<unknown>;
  saveSessionTools: (session: string, override: unknown) => Promise<unknown>;
} = await import(original);

test("session calls require a fresh owner revision and never retry a lost write", async () => {
  const tools = new SessionTools();
  const session = "n-1";
  let writes = 0, base = 3;
  const call:Call = async (path,init) => {
    if (path==="/v1/projects") return Response.json({settings_agents:true,agent_catalog:{open:2,enabled:true,policies:[{provider:"codex",revision:base}]}});
    expect(path).toBe("/v1/session-tools");
    if(String(init.body).includes('"change"')) {
      writes++;
      expect(JSON.parse(String(init.body))).toMatchObject({session,change:{session,provider:"codex",base:3,revision:0,rules:{enabled:false}}});
      throw Error("lost");
    }
    return Response.json({session,provider:"codex",revision:0,base:3});
  };
  const request=(body?:unknown)=>tools.answer(new Request("https://fixture.invalid",body?{method:"PUT",body:JSON.stringify(body)}:{}),session,call);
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
      if (String(init.body).includes('"change"')) { writes++; return refusal(); }
      return Response.json({ session, provider: "codex", revision: 0, base: 0 });
    };
    // The original page's own request and its own words for a failure.
    const real = globalThis.fetch;
    globalThis.fetch = Object.assign((input: RequestInfo | URL, init?: RequestInit) =>
      tools.answer(new Request(new URL(String(input), "https://fixture.invalid"), init), session, call), { preconnect: real.preconnect });
    const save = () => saveSessionTools(session, { schema: 1, calls: {
      targets: [{ agent: "antigravity", preset: "gemini-helium-high" }] } }).then(() => "saved", (e: Error) => e.message);
    try {
      await fetchSessionTools(session);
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
    } finally { globalThis.fetch = real; }
  } finally {
    globalThis.matrixAsk = before.ask;
    Object.defineProperty(globalThis, "window", { configurable: true, value: before.window });
  }
});
