import { matcher, fieldAt, readObject, textBody } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { initialInventory, sessionLogin } from "./sessionLogin.ts";
import type { Call } from "./service.ts";

const dataset = {user_id:"user",dataset_id:"alpha"};
const placement = {scope:"chosen",machine:"one",provider:"codex",version:"1",digest:"release"};
const projects = {session_login:true,accounts:[placement]};
const row = { label:"chosen",provider:"codex",primary:false,signed_in:false,generation:0,holds:[],
  pending:false,uncertain:false,can_login:true,can_logout:false };
const start = {operation:"request",machine_id:"one",provider_version:"1",generation_digest:"release",method:"chatgpt-subscription"};
const path = "/api/provider-accounts/bound-chosen/login";
function make(call:Call, map = new Map<string,string>()) {
  return (url:string, data?:unknown, source:unknown=projects) => sessionLogin(new Request("https://fixture.invalid"+url,
    data === undefined ? {} : data === null ? {method:"DELETE"} : { method:"POST",body:JSON.stringify(data) }),source,dataset,call,
    { getItem:k=>map.get(k)??null,setItem:(k,v)=>{map.set(k,v);} });
}

test("an uncertain login checks only the named receipt and never repeats begin",async()=>{
  const commands:string[]=[];
  const read = make(async (url,init)=>{
    if(url==="/v1/settings/providers") return Response.json({providers:[row]});
    expect(url).toBe("/v1/account/chosen");
    expect(new Headers(init.headers).get("x-matrix-provider-digest")).toBe("release");
    commands.push(textBody(init.body));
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
  expect(commands.map(s=>readObject(s))).toEqual([{tag:"begin_login",operation:"request"},...Array.from({length:2},()=>({tag:"login_status",request_id:"request"}))]);
  expect((await read("/api/providers/antigravity/auth/request",{code:"test"}))?.ok).toBe(false);
  expect(commands).toHaveLength(3);
});

for (const provider of ["antigravity","codex","grok"] as const) {
  test(provider + " shows only the current owner's live challenge after reload",async()=>{
    const google = provider === "antigravity";
    const address = google ? "https://accounts.google.com/o/oauth2/auth?state=synthetic" :
      provider === "grok" ? "https://accounts.x.ai/oauth2/device" : "https://auth.openai.com/codex/device";
    const source = {session_login:true,accounts:[{...placement,provider}]};
    const map = new Map<string,string>();
    const login = {request_id:"request",generation:1,state:"sent",expires_at_ms:Date.now()+60000,
      verification_url:address,input_required:google,...(google ? {} : {user_code:"DEMO-ONLY"})};
    let allowed = true;
    const call:Call = async (_,init)=>{
      expect(new Headers(init.headers).get("x-matrix-login-snapshot")).toBe("1");
      return allowed ? Response.json({owner:"new",brake_unseen:false,holds:[],login_confirmed:false,login}) :
        new Response(null,{status:403});
    };
    const read = (url:string)=>make(call,map)(url,undefined,source);
    const events = "/api/providers/"+provider+"/auth/request";
    expect((await read(events))?.ok).toBe(false);
    expect((await (await read(path+"s"))?.text())?.includes(address)).toBe(false);
    const reply = await read(events);
    expect(reply?.headers.get("cache-control")).toBe("no-store");
    const data: unknown = await reply?.json();
    expect(textBody(fieldAt(data,"events",0,"user_code")).split("\n")[0] === address).toBe(true);
    expect(fieldAt(data, "events", 0, "input_required")).toBe(google);
    if (!google) expect(textBody(fieldAt(data, "events", 0, "user_code")).endsWith("\nDevice code DEMO-ONLY")).toBe(true);
    expect([...map.values()]).toEqual(["bound-chosen"]);
    allowed=false;
    expect((await read(events))?.ok).toBe(false);
    allowed=true;
    login.expires_at_ms=1;
    expect(await (await read(events))?.json()).toEqual({request_id:"request",events:[]});
    login.request_id="different";
    expect((await read(events))?.ok).toBe(false);
  });
}

test("Start again releases failed and cancelled receipts only, never an unresolved cancellation",async()=>{
  for (const state of ["failed","cancelled","sending","sent","unknown","completed"]) {
    const commands:string[]=[];
    const read=make(async (_,init)=>{
      commands.push(textBody(readObject(init.body)["tag"]));
      return Response.json({owner:"new",brake_unseen:false,holds:[],login_confirmed:false,
        login:{request_id:"request",state,generation:1,expires_at_ms:0}});
    });
    const receipt=path+"s/request";
    expect(await (await read(receipt))?.json()).toMatchObject({cancel_requested:state==="cancelled"});
    expect(await (await read(receipt,null))?.json()).toMatchObject({cancel_requested:state==="cancelled" || state==="failed"});
    expect(commands).toEqual(["login_status","cancel_login"]);
  }
});

test("first account read can label the bound account but grants no controls or default", async () => {
  const offered = { ...projects, settings_providers: true };
  expect(initialInventory(projects, dataset)).toBeUndefined();
  expect(initialInventory({ ...offered, session_login: false }, { ...dataset })).toBeUndefined();
  expect(initialInventory({ ...offered, accounts: [placement, placement] }, { ...dataset })).toBeUndefined();
  expect(await initialInventory(offered, dataset)?.json()).toEqual({
    dataset,
    session_admission: "enabled",
    // No card for a service account, which this service does not have.
    retired_default_providers: matcher(expect.arrayContaining(["codex", "antigravity", "claude-code"])),
    registry: { revision: 0, defaults: {}, accounts: [
      { id: "bound-chosen", label: "chosen", provider_id: "codex", enabled: true },
    ] },
    account_controls: { loaded: false, accounts: [] },
  });
  expect(initialInventory(offered, dataset)).toBeUndefined();
});

test("only Grok device login is interactive among the added accounts", async () => {
  const commands:string[] = [];
  for (const provider of ["grok","codex-deepseek","deepseek-harness", "claude-deepseek","matrix-pi-openai","matrix-pi-deepseek"]) {
    const source = {session_login:true, accounts:[{...placement,provider}]};
    const read = make(async(url,init)=>{
      if(url==="/v1/settings/providers") return Response.json({providers:[{...row,provider}]});
      expect(new Headers(init.headers).get("x-matrix-provider-digest")).toBe("release");
      commands.push(textBody(readObject(init.body)["tag"]));
      return Response.json({owner:"new",brake_unseen:false,holds:[],login_confirmed:false,
        login:{request_id:"request",state:"sending",generation:1,expires_at_ms:0}});
    });
    const op = {...start,method:"xai-subscription"};
    if(provider==="grok") {
      expect((await read(path,start,source))?.ok).toBe(false);
      expect((await read(path,{...op,generation_digest:"old"},source))?.ok).toBe(false);
      expect((await read(path,op,source))?.ok).toBe(true);
    } else {
      expect((await read(path,op,source))?.ok).toBeFalsy();
    }
  }
  expect(commands).toEqual(["begin_login"]);
});

test("only confirmed places of this account can start, with a safe primary-only fallback", async () => {
  for (const provider of ["codex","antigravity"]) {
    const source={...projects,accounts:[{...placement,provider},{...placement,provider,scope:"second",machine:"two",account:"chosen"},
      {...placement,provider,scope:"different",machine:"other"}]};
    const sent:string[]=[];
    const map=new Map<string,string>();
    let secondary=false, main=true;
    const read=make(async (url,init)=>{
      if(url==="/v1/settings/providers") expect(new Headers(init.headers).get("x-matrix-login-places")).toBe("1");
      if(url==="/v1/settings/providers")return Response.json({providers:[
        {...row,provider,...(provider==="codex"?{sign_out:{}}:{}),can_login:main},
        ...(secondary ? [{...row,provider,label:"second",sign_out:{}}] : []),
        {...row,provider,label:"different"}]});
      sent.push(url);
      return Response.json({owner:"new",login_confirmed:false,brake_unseen:false,holds:[],
        login:{request_id:"request",state:"sent",generation:1,expires_at_ms:0}},
        {headers:{"x-matrix-login-machine":"two"}});
    },map);
    const get=async (id:string): Promise<unknown> => { const value:unknown = await (await read(path+"?machine_id="+id,undefined,source))?.json(); return value; };
    expect(await get("browser")).toMatchObject({available:false,methods:[],release:null});
    expect((await read(path,{...start,method:provider==="codex"?start.method:"google-subscription",machine_id:"browser"},source))?.status).toBe(409);
    expect(sent).toEqual([]);
    expect(map.size).toBe(0);
    expect(await get("")).toMatchObject({machines:["one"]});
    secondary=true;
    expect(await get("")).toMatchObject({machines:provider==="codex"?["one","two"]:["one"]});
    main=false;
    expect(await get("")).toMatchObject({machines:provider==="codex"?["one","two"]:[],available:provider==="codex"?["two"]:[]});
    if(provider==="codex"){
      expect(await (await read(path,{...start,machine_id:"two"},source))?.json()).toMatchObject({machine_id:"two",account_id:"bound-chosen"});
      expect(sent).toEqual(["/v1/account/second"]);
    }
  }
});

test("a fresh Claude challenge belongs only to its named Machine browser", async () => {
  const provider = "claude-code";
  const account = { ...placement, provider, fresh_subscription:true, machine_browser:true };
  const source = { session_login:true, accounts:[account, {...account,scope:"second"}] };
  const request = { ...start, method:"claude-subscription" };
  const auth = "/api/providers/claude-code/auth/request";
  const url = "https://claude.ai/oauth/authorize?state=fixture";
  const commands:string[] = [];
  const read = make(async (target,init) => {
    if (target === "/v1/settings/providers") return Response.json({providers:[{...row,provider},{...row,provider,label:"second"}]});
    expect(target).toBe("/v1/account/chosen");
    commands.push(textBody(init.body));
    return Response.json({owner:"new",login_confirmed:false,brake_unseen:false,holds:[],
      login:{request_id:"request",state:"sent",generation:1,expires_at_ms:Date.now()+10000,verification_url:url,input_required:true}});
  });
  for (const override of [{machine_browser:false},{fresh_subscription:false},{account:"another"}])
    expect(await read(path,request,{session_login:true,accounts:[{...account,...override}]})).toBeUndefined();
  expect(commands).toHaveLength(0);
  expect((await read(path,request,source))?.ok).toBe(true);
  expect((await read(path.replace("chosen","second"),request,source))?.ok).toBe(false);
  expect(await (await read(auth,undefined,source))?.json()).toMatchObject({events:[{verification_url:url,input_required:true}]});
  expect((await read(auth,{code:"fixture"},source))?.status).toBe(202);
  expect(commands.map(s=>readObject(s))).toEqual([{tag:"begin_login",operation:"request"},
    {tag:"login_status",request_id:"request"},{tag:"submit_login_code",request_id:"request",code:"fixture"}]);
});
