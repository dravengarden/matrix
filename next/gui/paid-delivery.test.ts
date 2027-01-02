import { readCommand } from "./fixture/inspect.ts";
import { expect } from "bun:test";
import { sleep, test } from "./fixture/time.ts";
import {Delivery} from "./dispatch.ts";
import {Memory,locks} from "./fixture/journal.ts";
import {Service} from "./service.ts";
import {decodeEntry,Refusal} from "../crates/service/contract.generated.ts";
import {decide} from "./paid.ts";

for (const again of [true,false]) test("refused paid send then " + (again ? "Send again" : "Take back"),async()=>{
  const mark="a".repeat(24);
  const reply=(b:unknown,s=200)=>Response.json(b,{status:s,headers:{"Matrix-Ledger":mark}});
  const bad=(rule:string)=>reply({tag:"error",field:"operation",rule,value:""},409);
  let ready=false;
  const closed=new Set<string>();
  const got=new Map<string,string>();
  const writes:string[]=[];
  const tab=()=> {
    const d=new Delivery("me", mark,new Memory(),async(_,init)=>{
      const {tag,session,operation}=readCommand(init?.body);
      const receipt=(tag:string)=>reply({tag,session,operation});
      if(tag==="close"){
        if(got.has(operation)) return receipt("accepted");
        closed.add(operation);
        return receipt("closed");
      }
      if(closed.has(operation)) return bad("operation closed");
      if(tag==="lookup") return got.has(operation) ? receipt("accepted") : bad("never accepted");
      if(tag==="prompt"&&!ready) return bad("not accepted: resume the session first");
      if(!got.has(operation)) {
        got.set(operation,tag);
        writes.push(tag);
      }
      if(got.get(operation)!==tag) return bad("operation conflict");
      return receipt(tag==="prompt"?"accepted":"stored");
    },()=>true,()=>undefined,locks(),()=>sleep(1));
    return new Service((p,i)=>d.call(p,i));
  };
  const item=decodeEntry({prompt:"two",text:"queued",state:{tag:"kept",reason:"Paid prompt not sent."}});
  if(item instanceof Refusal) throw new Error("fixture");
  const press=(send:boolean)=>decide(tab(),"n-a",item,send,()=>true);
  expect(await press(true)).toContain("resume");
  expect(writes).toEqual([]);
  ready=true;
  expect(await press(again)).toBe(again?"Accepted.":"Saved in Drafts.");
  await press(!again);
  await press(again);
  expect(writes).toEqual([again?"prompt":"save_draft"]);
});
