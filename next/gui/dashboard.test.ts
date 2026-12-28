import {test,expect} from "bun:test";
import {dashboard} from "./dashboard.ts";
import {machines} from "./placements.ts";
const dataset={user_id:"person",dataset_id:"fixture"};
const raw={settings_providers:true,settings_usage:true,settings_machines:true,settings_about:true,
 accounts:[{scope:"personal",machine:"work",provider:"codex"}],projects:[{name:"p",machine:"work"}]};
const row={label:"personal",provider:"codex",primary:true,signed_in:true,generation:3,holds:["Usage limit"],pending:false,uncertain:false,can_login:false,can_logout:false};
const api="/api/provider-accounts";
test("only the named worker reading crosses the old account boundary",async()=>{
 const called:string[]=[];
 const call=async(path:string)=>{
 called.push(path);
 if(path==="/v1/settings/providers")return Response.json({providers:[row]});
 if(path==="/v1/settings/usage")return Response.json({usage:[{label:"personal",turn:{read_ms:1000,total:24,cached:12}}]});
 throw Error(path);
 };
 const read=async(path:string)=>dashboard(new Request("https://example.test"+path),path,raw,dataset,call);
 expect(await(await read(api))?.json()).toMatchObject({dataset,registry:{accounts:[{id:"bound-personal",label:"personal"}]},account_controls:{accounts:[{state:"needs_attention",reason:"On hold · Usage limit"}]}});
 expect(await(await read(api+"/usage"))?.json()).toMatchObject({accounts:[{account_id:"bound-personal",signed_in:true,message:"On hold · Usage limit · 24 tokens · 12 cached · Read 1970-01-01T00:00:01.000Z"}]});
 expect(await(await read("/api/usage"))?.json()).toMatchObject({providers:[]});
 expect(called).toEqual(["/v1/settings/providers","/v1/settings/providers","/v1/settings/usage"]);
});
test("machine presence and capacity follow the service without changing projects",()=>{
 const rows=machines({...raw,machine_rows:[{machine:"work",connected:false,used:1,maximum:2,since_ms:100,version:"2.1"}]});
 expect(rows).toMatchObject([{id:"work",connected:false,status:"offline",schedulable:false,active_sessions:1,capacity:{max_sessions:2},components:[{version:"2.1"}],workspaces:[{id:"p"}]}]);
});
test("a closed offer makes no request and an ambiguous registry fails closed",async()=>{
 const request=new Request("https://example.test"+api);
 expect(await dashboard(request,api,{},dataset,async()=>{throw Error("unexpected read")})).toBeUndefined();
 await expect(dashboard(request,api,raw,dataset,async()=>Response.json({providers:[row,row]}))).rejects.toThrow();
});
