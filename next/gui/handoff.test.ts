import { readObject } from "./fixture/inspect.ts";
import {expect,test} from "bun:test";
import {handoff} from "./handoff.ts";
import type {Call} from "./service.ts";

test("agent switch pins the placement, submits plain text and leaves queued items untouched",async()=>{
  const writes:Record<string,unknown>[]=[];
  const call:Call=async (path,init)=>{
    expect(path).toBe("/v1/handoff");
    const q=readObject(init.body);writes.push(q);
    return Response.json(q["action"]==="stage"?
      {available:[],revision:1,applied:0,target:q["target"],machine:q["machine"],sources:q["sources"],resumed:false}:
      {available:[],revision:1,applied:1,sources:[],operation:"op",destination:"n-b",resumed:false});
  };
  const send=(path:string,body:unknown)=>handoff(call,"n-a",path,new Request("https://matrix.test/",{method:path==="context"?"PUT":"POST",body:JSON.stringify(body)}));
  const next_agent={agent_id:"service:codex:fixture",agent_revision:1,cwd:"demo",machine_id:"host",runtime_machine_id:"host",inherit_settings:true};
  const stage={revision:0,sources:["n-a"],next_agent};
  expect(await (await send("context",stage)).json()).toMatchObject({revision:1,next_agent});
  expect(writes[0]).toMatchObject({target:{provider:"codex",account:"fixture",project:"demo",linked:true}});
  const msg={revision:1,operation:"op",text:"hello",content:[]};
  expect((await send("context/send",{...msg,consume_queued_id:"q"})).status).toBe(409);
  expect((await send("context/send",{...msg,content:[{type:"image"}]})).status).toBe(409);
  expect(await (await send("context/send",msg)).json()).toMatchObject({session_id:"n-b",operation:"op",state:"accepted",source_trashed:false});
  expect(writes.length).toBe(2);
});
