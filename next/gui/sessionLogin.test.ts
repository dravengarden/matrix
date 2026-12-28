import { expect, test } from "bun:test";
import { sessionLogin } from "./sessionLogin.ts";
import type { Call } from "./service.ts";

const dataset = {user_id:"user",dataset_id:"alpha"};
const placement = {scope:"chosen",machine:"one",provider:"codex",version:"1",digest:"release"};
const projects = {session_login:true,accounts:[placement]};
const row = { label:"chosen",provider:"codex",primary:false,signed_in:false,generation:0,holds:[],
  pending:false,uncertain:false,can_login:true,can_logout:false };
const start = {operation:"request",machine_id:"one",provider_version:"1",generation_digest:"release",method:"chatgpt-subscription"};
const path = "/api/provider-accounts/bound-chosen/login";
function make(call:Call) {
  const map = new Map<string,string>();
  return (url:string, data?:unknown, source:unknown=projects) => sessionLogin(new Request("https://fixture.invalid"+url,
    data === undefined ? {} : { method:"POST",body:JSON.stringify(data) }),source,dataset,call,
    { getItem:k=>map.get(k)??null,setItem:(k,v)=>{map.set(k,v);} });
}

test("an uncertain login checks only the named receipt and never repeats begin",async()=>{
  const commands:string[]=[];
  const read = make(async (url,init)=>{
    if(url==="/v1/settings/providers") return Response.json({providers:[row]});
    expect(url).toBe("/v1/account/chosen");
    expect(new Headers(init.headers).get("x-matrix-provider-digest")).toBe("release");
    commands.push(String(init.body));
    if(commands.length===1) throw new Error("lost");
    return Response.json({owner:"new",login_confirmed:false,brake_unseen:false,holds:[],
      login:{request_id:"request",state:"sent",generation:1,expires_at_ms:Date.now()+10000,verification_url:"https://fixture.invalid/invalid",user_code:"private"}});
  });
  expect(await read(path,start,{})).toBeUndefined();
  expect((await read(path,{...start,machine_id:"different"}))?.ok).toBe(false);
  expect((await read(path,{...start,generation_digest:"old"}))?.ok).toBe(false);
  expect(commands).toHaveLength(0);
  expect((await read(path,start))?.ok).toBe(false);
  expect(await (await read("/api/provider-accounts/login-operations/request"))?.json()).toMatchObject({status:"active",account_id:"bound-chosen"});
  expect(await (await read("/api/providers/codex/auth/request"))?.json()).toEqual({request_id:"request",events:[]});
  expect(commands.map(s=>JSON.parse(s))).toEqual([{tag:"begin_login",operation:"request"},...Array.from({length:2},()=>({tag:"login_status",request_id:"request"}))]);
  expect((await read("/api/providers/antigravity/auth/request",{code:"test"}))?.ok).toBe(false);
  expect(commands).toHaveLength(3);
});
