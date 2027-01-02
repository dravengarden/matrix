import { fieldAt, readObject, textBody, required, invokeHook } from "./fixture/inspect.ts";
import {expect,test} from "bun:test";
import {BrowserJournal, confirmedTakeBack, Delivery, openWaiting, restored, type Entry, type Decision} from "./dispatch.ts";
import {Memory,locks} from "./fixture/journal.ts";
import type {Observed} from "./holds.ts";
import type {Call} from "./service.ts";
import {Service} from "./service.ts";

const session = "n-test";
const operation = "op";
const prompt = {tag:"prompt",session,operation,text:"  待って\n "};
const mark = "a".repeat(24);
const key = {session,operation};
const path = "/v1/commands";
const ok = {tag:"accepted",...key};
const reply = (body: unknown,status=200,stamp=mark) => Response.json(body,{status,headers:{"Matrix-Ledger":stamp}});
const fail = (rule: string,status=409) => reply({tag:"error",field:"operation",rule,value:""},status);
const post = (q: unknown): RequestInit => ({method:"POST",body:JSON.stringify(q)});
const wait = () => Bun.sleep(1);
const box = (call: Call, memory = new Memory(), alive = ()=>true) =>
  new Delivery("me",mark,memory,call,alive,()=>undefined,locks(),wait);

test("durable before fetch, same number and bytes through every cut including the reply body",async()=>{
  const journal = new Memory();
  let n=0, attempts=0;
  const delivery = box(async (url,init)=>{
    attempts++;
    expect(url).toBe(path);
    expect(new Headers(init.headers).get("matrix-ledger")).toBe(mark);
    expect(journal.rows[0]?.body).toBe(JSON.stringify(prompt));
    expect(init.body).toBe(journal.rows[0]?.body);
    switch (++n) {
      case 1: throw new Error("offline");
      case 2: return fail("not accepted: unavailable",502);
      case 3: return fail("still in progress");
      case 4: return fail("review required");
      case 5: return fail("sign-in required",401);
      case 6: return reply({...ok,operation:"other"});
      case 7: return reply({...ok,session:"wrong"});
      case 8: return reply("cut");
      default: return reply(ok);
    }
  },journal);
  expect(await (await delivery.call(path,post(prompt))).json()).toEqual(ok);
  expect(n).toBe(9);
  expect(attempts).toBe(9);
  expect(journal.rows).toHaveLength(0);
});

for(const winner of ["accepted","closed"]) test("refusal vs delayed copy: "+winner,async()=>{
  const sent: string[]=[];
  const delivery=box(async(url,init)=>{
    expect(url).toBe(path);
    const body = readObject(init.body);
    sent.push(textBody(body["tag"]));
    if(body["tag"]==="close"){
      expect(body).toEqual({tag:"close",...key});
      expect(new Headers(init.headers).get("matrix-ledger")).toBe(mark);
      return reply({...key,tag:winner});
    }
    return sent.length===1 ? fail("not accepted: unavailable") : reply(ok);
  });
  const answer=await new Service((p,i)=>delivery.call(p,i)).command(prompt);
  expect(answer.tag).toBe(winner==="closed"?"refused":"ok");
  expect(sent).toEqual(winner==="closed"?["prompt","close"]:["prompt","close","prompt"]);
});

test("an open page and a reload never adopt a restored ledger or another account's actions",async()=>{
  const journal = new Memory();
  const notices: string[]=[];
  let n=0;
  const send:Call=async(_,init)=>{
    expect(new Headers(init.headers).get("matrix-ledger")).toBe(mark);
    n++;
    return reply({tag:"error",field:"ledger",rule:"restored, check first",value:""},409,"b".repeat(24));
  };
  const open = new Delivery("me",mark,journal,send,()=>true,m=>notices.push(m),locks(),wait);
  const result=await open.call(path,post(prompt));
  expect(result.status).toBe(409);
  for(const owner of ["other","me"])
    await new Delivery(owner,"b".repeat(24),journal,send,()=>true,m=>notices.push(m),locks(),wait).resume();
  const fresh=new Delivery("me","b".repeat(24),journal,send,()=>true,()=>undefined,locks(),wait);
  await fresh.resume();
  expect((await fresh.call(path,post(prompt))).status).toBe(409);
  await Bun.sleep(20); // resume schedules the owner of each lane.
  expect(notices).toEqual([restored,restored]);
  expect(journal.rows[0]?.mark).toBe(mark);
  expect(n).toBe(1);
});

test("a replacement tab takes a cut request over, in order, with Stop independent",async()=>{
  const journal=new Memory();
  let signed=true;
  const old=box(async()=>{ signed=false; return fail("signed out",401); },journal,()=>signed);
  await old.call(path,post(prompt));
  const gate=Promise.withResolvers<void>();
  const sent:string[]=[];
  const endpoint:Call=async(_,init)=>{
    const q=readObject(init.body);
    sent.push(textBody(q["operation"]));
    if(q["tag"]==="prompt")await gate.promise;
    return reply({tag:q["tag"]==="rename"?"stored":"accepted",session,operation:q["operation"]});
  };
  const lock=locks();
  const tab=()=>new Delivery("me",mark,journal,endpoint,()=>true,()=>undefined,lock,wait);
  const page=tab();
  await Promise.all([page.resume(),tab().resume()]);
  const rename=page.call(path,post({tag:"rename",session,title:"second",operation:"later"}));
  await tab().call(path,post({tag:"stop",session,operation:"stop",prompt:operation}));
  expect(sent).toEqual(["op","stop"]);
  gate.resolve();
  await rename;
  expect(sent).toEqual(["op","stop","later"]);
});

test("class c calls and reads never enter the repeat path",async()=>{
  const memory=new Memory();
  let calls=0;
  const delivery=box(async()=>{calls++; throw new Error("cut");},memory);
  for(const [url,tag] of [["/v1/side","ask"],["/v1/account","submit_login_code"],["/v1/account/a","submit_login_code"],
    [path,"lookup"],["/v1/checks/test","start"],["/v1/repository/commit","commit"]] as const)
    await expect(delivery.call(url,post({tag,...key}))).rejects.toThrow("cut");
  expect(calls).toBe(6);
  expect(memory.rows).toEqual([]);
});

test("each numbered family repeats on the service hop only",async()=>{
  const seen:Entry[]=[];
  const memory=new Memory();
  let attempts=0;
  const delivery=box(async()=>{
    if(Boolean(++attempts%2) === true)throw new Error("cut");
    const row=memory.rows[0];
    if(row != null)seen.push(row);
    return reply(ok);
  },memory);
  for(const [url,tag] of [["/v1/account","begin_login"],["/v1/account/a","cancel_login"],["/v1/push","choose"],
    ["/v1/activity/stop","stop"],["/v1/calls/stop","stop"],["/v1/folders","create"],["/v1/trash","erase"],
    ["/v1/settings/agents","save"],["/v1/settings/skills","save"],["/v1/queue/lease","release"],
    ["/v1/delivery-policy","save"],["/v1/drafts/order","save"],["/v1/drafts/move","move"],["/v1/drafts/time","save"],
    ["/v1/pins","pin"],["/v1/calls/dismiss","dismiss"]] as const){
    await delivery.call(url,post({tag,...key,policy:{mode:"steer"}}));
    expect(seen.at(-1)?.path).toBe(url);
  }
  await delivery.call("/v1/uploads/"+"b".repeat(64),{method:"PUT",body:new Uint8Array([7,2])});
  expect(seen.at(-1)?.body).toEqual(new Uint8Array([7,2]));
});

test("a direct write is sent once and never kept",async()=>{
  const memory=new Memory();
  let n=0;
  const delivery=box(async()=>{ n++; expect(memory.rows).toHaveLength(0); throw new Error("cut"); },memory);
  const init: Observed={...post({tag:"begin_login",operation}),direct:true};
  await expect(delivery.call("/v1/account/a",init)).rejects.toThrow("cut");
  expect(n).toBe(1);
  expect(memory.rows).toHaveLength(0);
});

for(const tag of ["replace","withdraw"]) test(tag+" checks the source before changing an accepted queue row",async()=>{
  for(const result of ["closed","accepted"]){
    const sent:string[]=[];
    const delivery=box(async(_,init)=>{
      const q=readObject(init.body);
      sent.push(q["tag"]+":"+q["operation"]);
      return reply({session,operation:q["operation"],tag:q["tag"]==="close"?result:"accepted"});
    });
    const change=tag==="replace"?{text:"edited"}:{to_draft:true};
    const answer=await new Service((p,i)=>delivery.call(p,i)).command({...key,tag,prompt:"source",...change});
    expect(sent).toEqual(result==="closed"?["close:source"]:["close:source",tag+":op"]);
    expect(answer.tag).toBe(result==="closed"?"refused":"ok");
  }
});

test("a lost policy receipt accepts only the requested mode",async()=>{
  for(const mode of ["steer","next_turn"]){
    const service=new Service(async()=>reply({mode,revision:6},409));
    const answer=await service.deliveryPolicy(session,{mode:"steer",revision:5});
    expect(answer instanceof Response).toBe(mode!=="steer");
  }
});

test("stop processing a restored journal even when another action is waiting",async()=>{
  const journal=new Memory();
  let n=0;
  const delivery=box(async()=>{
    n++;
    return reply({tag:"error",field:"ledger",rule:"restored, check first",value:""},409,"f".repeat(24));
  },journal);
  await delivery.call(path,post(prompt));
  await delivery.call(path,post({...prompt,operation:"after"}));
  expect(n).toBe(1);
  expect(journal.rows[0]?.body).toBe(JSON.stringify(prompt));
});

test("a definite refusal cannot block its successor or release a late first copy", async()=>{
  const journal=new Memory();
  const sent:string[]=[];
  const delivery=box(async(_,init)=>{
    const q=readObject(init.body);
    sent.push(q["tag"]+":"+q["operation"]);
    if(q["tag"]==="close")return reply({tag:"closed",session,operation:q["operation"]});
    if(q["operation"]==="op")return fail("not accepted: unavailable");
    return reply({...ok,operation:q["operation"]});
  },journal);
  const [a,b]=await Promise.all([delivery.call(path,post(prompt)),delivery.call(path,post({...prompt,operation:"next"}))]);
  expect([a.status,b.status]).toEqual([409,200]);
  expect(sent).toEqual(["prompt:op","close:op","prompt:next"]);
});

test("a denied save cannot start a POST",async()=>{
  const journal=new Memory();
  journal.add=async()=>{throw new Error("not stored");};
  let n=0;
  const delivery=box(async()=>{n++;return reply(ok);},journal);
  await expect(delivery.call(path,post(prompt))).rejects.toThrow("not stored");
  expect(n).toBe(0);
});

for (const action of ["drafts/move","drafts/time","calls/stop","calls/dismiss","reviews","activity/stop","handoff"])
test(action + " closes on the source before reporting a refusal", async () => {
  const path = "/v1/" + action;
  const steps:string[]=[];
  const delivery=box(async (url,init)=>{
    const q=readObject(init.body);
    steps.push(url + ":" + q["session"] + ":" + q["operation"]);
    if (url === path) return new Response("conflict",{status:409,headers:{"Matrix-Ledger":mark}});
    return reply({...key,tag:"closed"});
  });
  const answer=await delivery.call(path,post({...key,to_session:"n-other",action:"send"}));
  expect(steps).toEqual([path+":n-test:op","/v1/commands:n-test:op"]);
  expect(await answer.text()).toBe("conflict");
});

test("a live second tab takes over on owner exit without a reload or overlapping POST", async () => {
  const journal=new Memory(), lock=locks();
  const first=Promise.withResolvers<void>(), disconnect=Promise.withResolvers<void>();
  const calls:string[]=[];
  let active=true;
  const original=new Delivery("me",mark,journal,async ()=>{
    calls.push("first");
    first.resolve();
    await disconnect.promise;
    active=false;
    return fail("away",503);
  },()=>active,()=>undefined,lock,wait);
  const done=original.call(path,post(prompt));
  await first.promise;
  const replacement=new Delivery("me",mark,journal,async ()=>{
    calls.push(active?"overlap":"second");
    return reply(ok);
  },()=>true,()=>undefined,lock,wait);
  await replacement.resume();
  await Bun.sleep(10);
  disconnect.resolve();
  await done;
  for(let i=0; i<100 && journal.rows.length > 0; i++) await wait();
  expect(calls).toEqual(["first","second"]);
  expect(journal.rows).toEqual([]);
});

test("an offline burst leaves a slot for Stop and never runs more than four requests", async () => {
  const release=Promise.withResolvers<void>();
  const started:string[]=[];
  const delivery=box(async (_,init)=>{
    const q=readObject(init.body);
    started.push(textBody(q["tag"]));
    await release.promise;
    return reply({tag:"accepted",session:q["session"],operation:q["operation"]});
  });
  const work=Array.from({length:8},(_,i)=>delivery.call(path,post({...prompt,session:"n-"+i})));
  await Bun.sleep(20);
  work.push(delivery.call(path,post({tag:"stop",session:"n-0",prompt:"op",operation:"stop"})));
  await Bun.sleep(20);
  const initial=started.slice();
  release.resolve();
  await Promise.all(work);
  expect(initial).toEqual(["prompt","prompt","prompt","stop"]);
  expect(started).toHaveLength(9);
});

test("a busy reply repeats the original prompt under its ledger and operation", async () => {
  const posts: unknown[] = [];
  const delivery = box(async (url, init) => {
    posts.push([url, init.body, new Headers(init.headers).get("matrix-ledger")]);
    return posts.length === 1 ? fail("not accepted: session busy, retry with the same operation ID") : reply(ok);
  });
  expect((await delivery.call(path, post(prompt))).ok).toBe(true);
  const expected = [path, JSON.stringify(prompt), mark];
  expect(posts).toEqual([expected, expected]);
});

test("busy update pauses twice without blocking a prompt, then closes once", async()=>{
  const busy="not accepted: session busy, retry with the same operation ID";
  const journal=new Memory();
  const gate=Promise.withResolvers<void>(), paused=Promise.withResolvers<void>();
  const steps:string[]=[], delays:number[]=[];
  const delivery=new Delivery("me",mark,journal,async(_,init)=>{
    const q=readObject(init.body);
    steps.push(textBody(q["tag"]));
    if(q["tag"]==="prompt") return reply(ok);
    return q["tag"]==="close"?reply({tag:"closed",session,operation:q["operation"]}):fail(busy);
  },()=>true,()=>undefined,locks(),async ms=>{delays.push(ms);paused.resolve();await gate.promise;});
  delivery.resends.session=()=>"codex";
  const update=delivery.call(path,post({tag:"hibernate",session,operation:"update",reload:true}));
  await paused.promise;
  expect((await delivery.call(path,post(prompt))).ok).toBe(true);
  gate.resolve();
  expect((await update).status).toBe(409);
  expect(delays).toEqual([125,250]);
  expect(steps).toEqual(["hibernate","prompt","hibernate","hibernate","close"]);
  expect(journal.rows).toEqual([]);
});

test("an unmarked answer is inconclusive, a refused write survives a lost close as close only",async()=>{
  const journal=new Memory();
  let live=true;
  const steps:string[]=[];
  const endpoint:Call=async(_,init)=>{
    const q=readObject(init.body);
    steps.push(textBody(q["tag"]));
    if(steps.length===1)return Response.json(ok);
    if(steps.length===2)return fail("not accepted: session changed, retry with the same operation ID");
    if(steps.length===3){live=false;throw new Error("cut");}
    return reply({tag:"closed",...key});
  };
  await box(endpoint,journal,()=>live).call(path,post(prompt));
  expect(journal.rows).toHaveLength(1);
  await box(endpoint,journal).resume();
  await Bun.sleep(30);
  expect(steps).toEqual(["prompt","prompt","close","close"]);
  expect(journal.rows).toHaveLength(0);
});

test("large uploads get the slow-line budget",async()=>{
  const originalTimeout=required(Object.getOwnPropertyDescriptor(AbortSignal,"timeout")); const timeout=AbortSignal.timeout.bind(AbortSignal);
  let ms=0;
  try {
    AbortSignal.timeout=n=>{ms=n;return timeout(n);};
    await box(async()=>reply({})).call("/v1/uploads/"+"b".repeat(64),{method:"PUT",body:new Uint8Array(8_000_000)});
    expect(ms).toBe(350000);
  } finally { Object.defineProperty(AbortSignal,"timeout",originalTimeout); }
});

for(const again of [true,false]) test("restore decision survives reload and belongs to one tab: "+again,async()=>{
  const journal=new Memory(), lock=locks();
  const fresh="e".repeat(24);
  const sent:string[]=[];
  const endpoint:Call=async(_,init)=>{
    const q=readObject(init.body);
    if(new Headers(init.headers).get("matrix-ledger")===mark)
      return reply({tag:"error",field:"ledger",rule:"restored, check first",value:""},409,fresh);
    sent.push(textBody(init.body));
    return reply({...ok,operation:q["operation"]},200,fresh);
  };
  await box(endpoint,journal).call(path,post(prompt));
  const tab=async(owner="me")=>{
    const page=new Delivery(owner,fresh,journal,endpoint,()=>true,()=>undefined,lock,wait);
    let item:Decision|undefined;
    page.onDecision=d=>{item=d;};
    await page.resume();
    return item;
  };
  expect(await tab("someone else")).toBeUndefined();
  const a=await tab(), b=await tab();
  expect(a?.text).toBe(prompt.text);
  expect(b?.session).toBe(session);
  expect(sent).toHaveLength(0);
  if(a == null||b == null)throw new Error("Missing restore choices");
  await Promise.all([a.decide(again),b.decide(true)]);
  await Bun.sleep(20);
  expect(await tab()).toBeUndefined();
  expect(journal.rows).toHaveLength(0);
  expect(sent).toHaveLength(Number(again));
  if(again){
    const q=readObject(sent[0]);
    expect(fieldAt(q, "operation")).not.toBe(operation);
    expect({...q,operation}).toEqual(prompt);
  }
});

test("120 waiting sessions share three slots and reserve one for Stop",async()=>{
  const journal=new Memory(), release=Promise.withResolvers<void>();
  let open=0,peak=0;
  const sender=box(async(_,init)=>{
    const q=readObject(init.body);
    peak=Math.max(peak,++open);
    if(q["tag"]!=="stop")await release.promise;
    open--;
    return reply({tag:"stored",operation:q["operation"],session:q["session"]});
  },journal);
  const writing=Array.from({length:120},(_,i)=>sender.call(path,post({tag:"rename",title:"one",session:"n-"+i,operation:"edit-"+i})));
  await Bun.sleep(20);
  expect(open).toBe(3);
  expect(journal.rows.length).toBe(120);
  await sender.call(path,post({tag:"stop",session,operation:"stop",prompt:operation}));
  expect(peak).toBe(4);
  release.resolve();
  await Promise.all(writing);
  expect(journal.rows).toHaveLength(0);
});

test("a cut before the request journal commit also has a restore decision",async()=>{
  const old=Object.getOwnPropertyDescriptor(globalThis,"localStorage");
  const journal=new Memory();
  const delivery=box(async()=>{throw new Error("unexpected network");},journal);
  const prior="d".repeat(24);
  let decision:Decision|undefined;
  delivery.onDecision=d=>{decision=d;};
  try {
    Object.defineProperty(globalThis,"localStorage",{configurable:true,value:{getItem:()=>"waiting:"+prior}});
    await delivery.keepPrevious(prior,prompt,[]);
    expect(decision).toMatchObject({text:prompt.text,restored:true});
    expect(journal.rows[0]?.mark).toBe(prior);
    await decision?.decide(false);
    expect(journal.rows).toHaveLength(0);
  } finally {
    if(old != null)Object.defineProperty(globalThis,"localStorage",old);
    else Reflect.deleteProperty(globalThis,"localStorage");
  }
});

test("only another ledger is told as a restore",async()=>{
  for (const [prior,restored] of [["d".repeat(24),true],["0".repeat(24),false]] as const) {
    const journal=new Memory();
    const delivery=box(async()=>{throw new Error("unexpected network");},journal);
    let decision:Decision|undefined;
    delivery.onDecision=d=>{decision=d;};
    await journal.add({id:"r",owner:delivery.owner,mark:prior,lane:"l",path:"/v1/commands",method:"POST",headers:[],body:JSON.stringify(prompt)});
    await delivery.showPrevious();
    expect(decision?.restored).toBe(restored);
  }
});

for (const status of [507,502,413]) test("slow prompt explains "+status+" and continues in order",async()=>{
  const journal=new Memory(), delays:number[]=[], sent:string[]=[];
  const blocked=Promise.withResolvers<void>(), resume=Promise.withResolvers<void>();
  const notices:string[]=[];
  let live=true, count=0;
  const delivery=new Delivery("me",mark,journal,async(_,init)=>{
    sent.push(textBody(init.body));
    const q=readObject(init.body);
    if(q["session"]===session && ++count<=7) return reply({},status,status===413?"":mark);
    return reply({...ok,operation:q["operation"],session:q["session"]});
  },()=>live,()=>{},locks(),async ms=>{
    delays.push(ms);
    if(delays.length===7){blocked.resolve();await resume.promise;}
  },5);
  delivery.onSlow=(_id,item)=>notices.push(item?.reason??"clear");
  const first=delivery.call(path,post(prompt));
  await blocked.promise;
  const later=delivery.call(path,post({...prompt,operation:"second"}));
  expect((await delivery.call(path,post({...prompt,session:"n-other"}))).ok).toBe(true);
  await Bun.sleep(20);
  resume.resolve();
  await Promise.all([first,later]);
  live=false;
  expect(notices[0]).toContain(status===507?"Storage is full":String(status));
  expect(notices.at(-1)).toBe("clear");
  expect(delays.slice(0,7)).toEqual([125,250,500,1000,2000,4000,5000]);
  expect(sent.slice(0,7)).toEqual(Array.from({length:7},()=>JSON.stringify(prompt)));
  expect(sent.slice(7).map(body=>readObject(body)["operation"])).toEqual(["op","op","second"]);
  expect(journal.rows).toEqual([]);
});

test("take back persists close before reload and never retries the cancelled text",async()=>{
  const journal=new Memory(), lock=locks(), resumed=Promise.withResolvers<void>();
  const paused=Promise.withResolvers<void>();
  const arrived=Promise.withResolvers<()=>Promise<void>>();
  const posts:string[]=[];
  let active=true;
  const page=new Delivery("me",mark,journal,async(_,init)=>{
    posts.push(textBody(readObject(init.body)["tag"]));
    return reply({},507);
  },()=>active,()=>{},lock,()=>paused.promise,5);
  page.onSlow=(_,item)=>{ if(item != null) arrived.resolve(()=>item.stop()); };
  const sending=page.call(path,post(prompt));
  await (await arrived.promise)();
  active=false;
  paused.resolve();
  await sending;
  expect(journal.rows[0]?.body).toBe(JSON.stringify(prompt));
  const second=new Delivery("me",mark,journal,async(_,init)=>{
    const q=readObject(init.body);
    expect(q["operation"]).toBe(operation);
    posts.push(textBody(q["tag"]));
    if(posts.length===2) throw Error("lost close");
    return reply({tag:"closed",...key});
  },()=>true,t=>{ if(t.startsWith("Taken back")) resumed.resolve(); },lock,wait,5);
  await second.resume();
  await resumed.promise;
  expect(posts).toEqual(["prompt","close","close"]);
  expect(journal.rows).toEqual([]);
});

test("taking back a hung write never claims success when acceptance won",async()=>{
  const notices:string[]=[];
  const entered=Promise.withResolvers<()=>Promise<void>>();
  const late=Promise.withResolvers<Response>();
  const page=new Delivery("me",mark,new Memory(),()=>late.promise,()=>true,t=>notices.push(t),locks(),wait,5);
  page.onSlow=(_,item)=>{ if(item != null) entered.resolve(()=>item.stop()); };
  const sending=page.call(path,post(prompt));
  await (await entered.promise)();
  late.resolve(reply(ok));
  expect((await sending).ok).toBe(true);
  expect(notices).toEqual(["It was already accepted."]);
});

test("only a matched Take back close lets the page return the composer text",async()=>{
  const requested=Promise.withResolvers<()=>Promise<void>>();
  const page=new Delivery("me",mark,new Memory(),async(_,init)=>{
    const q=readObject(init.body);
    return q["tag"]==="close" ? reply({...key,tag:"closed"}) : reply({},507);
  },()=>true,()=>{},locks(),wait,5);
  page.onSlow=(_,item)=>{ if(item != null) requested.resolve(()=>item.stop()); };
  const sending=new Service(async(path,init)=>{
    const response=await page.call(path,init);
    expect(confirmedTakeBack(response,session,operation)).toBe(true);
    expect(confirmedTakeBack(response,session,"different")).toBe(false);
    return response;
  }).command(prompt);
  await (await requested.promise)();
  expect(await sending).toMatchObject({tag:"refused",takenBack:true});
  const lookalike=new Service(async()=>fail("not accepted: Taken back. It can never run."));
  expect(await lookalike.command(prompt)).not.toHaveProperty("takenBack");
});

test("a database that never opens is given up, and one that opens late is closed",async()=>{
  const before=globalThis.indexedDB;
  const asked:Record<string,unknown>[]=[];
  let answer:(value:Record<string,unknown>)=>void=()=>undefined;
  Object.defineProperty(globalThis,"indexedDB",{configurable:true,value:{open:()=>{
    const request:Record<string,unknown>={}; asked.push(request); queueMicrotask(()=>answer(request)); return request;
  }}});
  try {
    expect(await openWaiting(20).then(()=>"open",String)).toContain("does not answer");
    let closed=0;
    const late=asked[0]??{};
    late["result"]={close:()=>{closed++;}};
    (()=>invokeHook(late["onsuccess"]))();
    expect(closed).toBe(1);
    // The first open fails, the second one brings the rows.
    answer=request=>{
      if(asked.length===2)return (()=>invokeHook(request["onerror"]))();
      const read={result:[]};
      const tx:Record<string,unknown>={objectStore:()=>({index:()=>({getAll:()=>{queueMicrotask(()=>(()=>invokeHook(tx["oncomplete"]))());return read;}})})};
      request["result"]={transaction:()=>tx,close:()=>undefined};
      (()=>invokeHook(request["onsuccess"]))();
    };
    expect(await new BrowserJournal().pending("owner")).toEqual([]);
    expect(asked.length).toBe(3);
  } finally {
    Object.defineProperty(globalThis,"indexedDB",{configurable:true,value:before});
  }
});

test("after a way back a waiting text is confirmed once by a service without marks",async()=>{
  const journal=new Memory();
  let live=true;
  const sent:string[]=[];
  // The new service goes away after it stored the text.
  await box(async()=>{live=false;throw new Error("cut");},journal,()=>live).call(path,post(prompt));
  expect(journal.rows).toHaveLength(1);
  const taken=new Set<string>();
  const back=box(async(_,init)=>{
    const q=readObject(init.body);
    sent.push(q["tag"]+":"+q["operation"]);
    if(q["operation"]==="no")return Response.json({tag:"error",field:"operation",rule:"not accepted: unavailable",value:""},{status:409});
    if(q["tag"]!=="prompt")return new Response("unknown variant",{status:422});
    taken.add(textBody(q["operation"]));
    return Response.json({tag:"accepted",session,operation:q["operation"]});
  },journal);
  back.older=true;
  await back.resume();
  await Bun.sleep(30);
  expect(journal.rows).toHaveLength(0);
  expect([...taken]).toEqual([operation]);
  expect((await back.call(path,post({...prompt,operation:"next"}))).status).toBe(200);
  // It closes no number, so its refusal gives the text back at once.
  const refused=await back.call(path,post({...prompt,operation:"no"}));
  expect([refused.status,fieldAt(await refused.json(), "rule")]).toEqual([409,"not accepted: unavailable"]);
  expect(await back.close(session,"next")).toBe(false);
  expect(sent).toEqual(["prompt:op","prompt:next","prompt:no"]);
  expect(journal.rows).toHaveLength(0);
});

test("a service without marks never runs what was taken back, nor an unchecked Resume",async()=>{
  const journal=new Memory();
  let live=true;
  const held={...prompt,operation:"taken"};
  await box(async()=>{live=false;throw new Error("cut");},journal,()=>live).call(path,post(held));
  const row=required(journal.rows[0]);
  await journal.update({...row,refusal:{status:409,text:JSON.stringify({tag:"error",field:"operation",rule:"not accepted: Taken back. It can never run.",value:""})}});
  const sent:string[]=[];
  live=true;
  const back=box(async(_,init)=>{sent.push(textBody(init.body));return Response.json(ok);},journal,()=>live);
  back.older=true;
  await back.resume();
  const resume=await back.call(path,post({tag:"resume",session:"n-other",operation:"r",pause_mark:"a".repeat(64)}));
  expect(resume.status).toBe(409);
  await Bun.sleep(20);
  live=false;
  expect(sent).toEqual([]);
  expect(journal.rows.map(r=>fieldAt(JSON.parse(String(r.body)), "operation"))).toEqual(["taken"]);
});

test("a frozen lock holder cannot strand the head or let the next prompt pass it", async () => {
  const journal = new Memory(), lock = locks();
  const release = Promise.withResolvers<void>();
  const frozen = lock.request("sleeping", () => release.promise);
  const lane = JSON.stringify(["me",mark,session]);
  await journal.add({id:"sleeping",owner:"me",lane,mark,path,method:"POST",headers:[],body:JSON.stringify(prompt)});
  const seen: string[] = [];
  const delivery = new Delivery("me",mark,journal,async (_,init)=>{
    const q = readObject(init.body);
    seen.push(textBody(q["operation"]));
    return reply({...ok,operation:q["operation"]});
  },()=>true,()=>undefined,lock,wait,100,20);
  try {
    await Promise.race([delivery.call(path,post({...prompt,operation:"later"})),Bun.sleep(500)]);
    expect(seen).toEqual(["op","later"]);
    expect(journal.rows).toEqual([]);
  } finally { release.resolve(); await frozen; }
});

test("a thawed sender stops when its prompt was already recovered", async () => {
  const journal=new Memory(), lock=locks();
  const started=Promise.withResolvers<void>(), thaw=Promise.withResolvers<void>();
  let old=0, fresh=0;
  const first=new Delivery("me",mark,journal,async()=>{
    old++;
    started.resolve();
    await thaw.promise;
    return reply({},503);
  },()=>true,()=>undefined,lock,wait);
  const original=first.call(path,post(prompt));
  await started.promise;
  const second=new Delivery("me",mark,journal,async(_,init)=>{
    expect(textBody(init.body)).toBe(JSON.stringify(prompt));
    fresh++;
    return reply(ok);
  },()=>true,()=>undefined,lock,wait,100,20);
  await second.resume();
  for (let i=0;i<200 && (fresh === 0 || Number.isNaN(fresh));i++) await wait();
  thaw.resolve();
  await original;
  expect([old,fresh]).toEqual([1,1]);
  expect(journal.rows).toEqual([]);
});
