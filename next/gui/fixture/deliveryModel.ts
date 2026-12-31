import { fieldAt, readObject, textBody, objects } from "./inspect.ts";
// A seeded schedule over two actual HTTP routers, the second using a
// released older copy. The signed-in identity stays the same throughout.
import {strict as assert} from "node:assert";
import {Delivery, ledger, restored} from "../dispatch.ts";
import {Memory,locks} from "./journal.ts";

const [first, backup] = process.argv.slice(2);
assert((first != null && first !== "") && (backup != null && backup !== "") && [first,backup].every(url=>/^http:\/\/127\.0\.0\.1:\d+$/u.test(url)));
let base = first;
const session = "n-a";
const path = "/v1/commands";
const post = (body: unknown):RequestInit => ({method:"POST",headers:{"content-type":"application/json"},body:JSON.stringify(body)});
const mark = ledger(await fetch(base+path,post({tag:"history",session})));
assert((mark != null && mark !== ""));
let seed=719;
const roll=()=> (seed=(Math.imul(seed,1664525)+1013904223)>>>0)%11;
const prior=new Map<string,string>();
const journal=new Memory();
const notices:string[]=[];
const lock=locks();
const tab=()=>new Delivery("reader",mark,journal,async (url,init)=>{
  assert.equal(url,path);
  assert.equal(new Headers(init.headers).get("matrix-ledger"),mark);
  const body=textBody(init.body);
  const q=readObject(body);
  const id=textBody(q["tag"])+textBody(q["operation"]);
  const again=prior.has(id);
  if(again)assert.equal(body,prior.get(id));
  prior.set(id,body);
  const cut=roll();
  if(!again && cut<3)throw new Error("lost request");
  await Bun.sleep(roll());
  const result=await fetch(base+path,init);
  if(!again && cut<7)throw new Error("lost receipt");
  return result;
},()=>true,text=>notices.push(text),lock,()=>Bun.sleep(2));
const a=tab(), b=tab();
const accepted:string[]=[];
for(let i=0;i<32;i++){
  const operation="page-"+i;
  const payload={tag:"prompt",session,operation,text:"hello"};
  const close=()=>b.close(session,operation);
  const send=async()=>a.call(path,post(payload));
  const [response,closed]=i%3===0 ? await Promise.all([send(),close()]) :
    i%3===1 ? [await send(),await close()] as const : await close().then(async c=>[await send(),c] as const);
  assert.equal(response.ok,!closed);
  if(!closed)accepted.push(operation);
  for(const late of await Promise.all([0,1].map(()=>fetch(base+path,post(payload))))) {
    assert.equal(late.ok,!closed);
    if(closed)assert.equal(fieldAt(await late.json(), "rule"),"operation closed");
  }
}
assert(accepted.length>=10 && accepted.length<=22);
const history=async()=> objects(fieldAt(await (await fetch(base+path,post({tag:"history",session}))).json(), "items")).map(x=>textBody(x["prompt"]));
assert.deepEqual(await history(),accepted);
assert.equal(journal.rows.length,0);
base=backup;
const stale=await a.call(path,post({tag:"prompt",session,operation:accepted[0],text:"hello"}));
assert.equal(stale.status,409);
assert.equal(notices.at(-1),restored);
assert.deepEqual(await history(),[]);
assert.equal(journal.rows[0]?.mark,mark);
