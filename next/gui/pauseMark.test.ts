import { fieldAt, readObject, textBody } from "./fixture/inspect.ts";
import { expect } from "bun:test";
import { sleep, test } from "./fixture/time.ts";
import {Delivery} from "./dispatch.ts";
import {Memory, locks} from "./fixture/journal.ts";
import {Matrix} from "./line.ts";
import {Service, type Call} from "./service.ts";
import type {Json} from "./wire.ts";

const session = "n-test", ledger = "a".repeat(24);
const initial = "a".repeat(64), newer = "b".repeat(64);
const reply = (data: unknown, status = 200) => Response.json(data, {status, headers: {"Matrix-Ledger": ledger}});
const refusal = (why:string) => reply({tag:"error", field:"operation", value:session, rule:"not accepted: "+why},409);
const busy = () => refusal("session busy, retry with the same operation ID");
const press = (page:Matrix, paused:boolean) => page.receive({type:"set_paused",session_id:session,paused});

function fixture(stop:boolean, running:boolean, write:(q:Json)=>Promise<Response>) {
  const summary = {session, title:"t", created_ms:1, changed_ms:1, last:3, activity:"idle",
    approvals:0, questions:0, queued:1, start:{tag:"ready"}, provider:"codex"};
  const state = {mark:initial};
  const call:Call = async (_,init)=>{
    const q = readObject(init.body);
    if (q["tag"] === "list") return reply({tag:"listing", sessions:[{...summary,paused:true}]});
    if (q["tag"] !== "history") return write(q);
    const queue = {prompts:["a"]};
    const held = stop && state.mark === initial;
    const items = [{prompt:"a",text:"a",state:{tag:"waiting",reason:{tag:"queued"}}}];
    return reply({tag:"record", pause_mark:state.mark, queue, ...(held ? {stopped_queue:queue} : {}),
      summary:{...summary,paused:held ? undefined : true},
      items:running ? [...items,{prompt:"work",text:"work",state:{tag:"running"}}] : items});
  };
  return {state,call};
}

test("a new hold during the last 300 ms prevents the final retry for either queue", async ()=>{
  await Promise.all([false,true].map(async stop=>{
    const marks:unknown[]=[];
    const {state,call} = fixture(stop,false,async q=>{
      marks.push(textBody(q["pause_mark"]));
      if (marks.length===10) setTimeout(()=>{state.mark=newer;},100);
      return busy();
    });
    const messages:Json[]=[];
    const line = new Matrix(new Service(call));
    await line.connect(m=>messages.push(m),{queue_control:true});
    await line.changed(session);
    await press(line,false);
    line.close();
    expect(marks).toEqual(Array(10).fill(initial));
    expect(messages.findLast(m=>m["type"]==="session_updated")).toMatchObject({session:{paused:true}});
    expect(messages.findLast(m=>m["type"]==="error")?.["message"]).toContain("paused again");
  }));
}, 8000);

for (const stop of [false,true]) for (const action of ["Pause","full Stop","second tab"]) {
  test(`${action} reaches the service before a hung ${stop?"Stop":"manual"} Resume answers or the page closes`,async()=>{
    const entered=Promise.withResolvers<void>(), release=Promise.withResolvers<void>();
    const journal=new Memory(), lock=locks();
    const writes:string[]=[];
    const {state,call}=fixture(stop,action==="full Stop",async q=>{
      const tag=String(q["tag"]);
      writes.push(tag);
      const key={session,operation:q["operation"]};
      if(tag==="close") return reply({...key,tag:"closed"});
      if(tag==="stop" || q["paused"]===true) {
        state.mark=newer;
        return reply({...key,tag:tag==="stop"?"accepted":"stored"});
      }
      entered.resolve();
      await release.promise;
      if(q["pause_mark"]!==state.mark) return refusal("The queue was paused again.");
      return reply({...key,tag:stop?"accepted":"stored"});
    });
    const tab=async()=>{
      const delivery=new Delivery("person",ledger,journal,call,()=>true,()=>{},lock,()=>sleep(1));
      const line=new Matrix(new Service((p,i)=>delivery.call(p,i)));
      delivery.resends.session = id => line.sessionProvider(id);
      line.ledger=()=>ledger;
      await line.connect(()=>{},{queue_control:true,session_reload:true});
      await line.changed(session);
      return line;
    };
    const first=await tab(), other=action==="second tab"?await tab():first;
    const resume=press(first,false);
    await entered.promise;
    const hold=action==="full Stop"?other.reload(session,"POST",true):press(other,true);
    try {
      await Promise.race([hold,sleep(300)]);
      expect(state.mark).toBe(newer);
      expect(journal.rows).toHaveLength(1);
      expect(fieldAt(JSON.parse(String(journal.rows[0]?.body)), "pause_mark")).toBe(initial);
    } finally {
      first.close();
      if(other!==first) other.close();
      release.resolve();
      await Promise.all([resume,hold]);
    }
    expect(writes).toEqual([stop?"resume":"pause",action==="full Stop"?"stop":"pause","close"]);
    expect(journal.rows).toHaveLength(0);
  });
}

for (const stop of [false,true]) for (const secondTab of [false,true]) {
  test(`Resume waits for a cut ${stop?"full Stop":"Pause"} on ${secondTab?"another tab":"this page"} and uses its receipt`,async()=>{
    const journal=new Memory(), lock=locks();
    const cut=Promise.withResolvers<void>(), retry=Promise.withResolvers<void>();
    const warnings:string[]=[], releases:Json[]=[];
    let first=true;
    const {call}=fixture(false,true,async q=>{
      const key={session,operation:q["operation"]};
      if(q["tag"]==="stop" || q["paused"]===true) {
        expect(q["pause_mark"]).toBeUndefined();
        if(first){first=false; cut.resolve(); throw Error("cut");}
        const result=reply({...key,tag:stop?"accepted":"stored"});
        result.headers.set("matrix-pause-mark",newer);
        return result;
      }
      releases.push(q);
      return reply({...key,tag:stop?"accepted":"stored"});
    });
    const tab=async()=>{
      const delivery=new Delivery("person",ledger,journal,call,()=>true,t=>warnings.push(t),lock,()=>retry.promise);
      const line=new Matrix(new Service((p,i)=>delivery.call(p,i)));
      delivery.resends.session = id => line.sessionProvider(id);
      line.ledger=()=>ledger;
      await line.connect(m=>{if(m["type"]==="error") warnings.push(String(m["message"]));},{queue_control:true,session_reload:true});
      await line.changed(session);
      return line;
    };
    const a=await tab(), b=secondTab?await tab():a;
    const hold=stop?a.reload(session,"POST",true):press(a,true);
    await cut.promise;
    const release=press(b,false);
    await sleep(15);
    expect(releases).toEqual([]);
    retry.resolve();
    await Promise.all([hold,release]);
    a.close();
    if(secondTab)b.close();
    expect(releases).toHaveLength(1);
    expect(releases[0]).toMatchObject({tag:stop?"resume":"pause",pause_mark:newer});
    expect(warnings).toEqual([]);
    expect(journal.rows).toEqual([]);
  });
}
