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
