import { NotSaved, refused } from "./notSaved.ts";
import { agentTools } from "./agentCatalog.ts";
import { array, record } from "../crates/service/contract.generated.ts";
import { decodeSessionPolicy, Refusal, type T_SessionPolicy } from "../crates/service/preferences/contract.generated.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

function presets(provider:unknown){
  if(provider==="codex")return [{id:"astra-6-3-medium",name:"Astra 6.3 · Medium",detail:"GPT-6.3-Astra · Medium reasoning",is_default:true,values:{model:"gpt-6.3-astra",reasoning_effort:"medium"}},
    {id:"astra-6-3-low",name:"Astra 6.3 · Low",detail:"GPT-6.3-Astra · Low reasoning",is_default:false,values:{model:"gpt-6.3-astra",reasoning_effort:"low"}},
    {id:"luna-6-low",name:"Luna 6 · Low",detail:"GPT-6-Luna · Low reasoning",is_default:false,values:{model:"gpt-6-luna",reasoning_effort:"low"}}];
  if(provider==="antigravity")return ["neon","helium"].flatMap(id=>(id==="neon"?["High","Extra","Low"]:["High","Low"]).map(level=>{
    const effort=level==="Extra"?"xhigh":level.toLowerCase();
    return {id:"gemini-"+id+"-"+effort,name:(id==="neon"?"Gemini 4 Neon":"Gemini Helium")+" · "+level,
      detail:level+" thinking",is_default:id==="neon" && level==="High",
      values:{model:id==="neon"?"gemini-4-neon":"gemini-helium",thought_level:effort}};
  }));
  if(provider==="claude-code")return ["default","high"].map(effort=>({id:"opus-"+effort,name:"Opus · "+(effort==="high"?"High":"Recommended"),
    detail:effort==="high"?"High effort":"Model default effort",is_default:effort==="default",values:{model:"opus",effort}}));
  return [];
}

function translate(body: unknown): Json | undefined {
  if (!record(body) || body["schema"] !== 1 || Object.keys(body).some(k=>!["schema","calls","memory"].includes(k))) return undefined;
  const mem=body["memory"];
  if(mem!==undefined && (!record(mem) || Object.keys(mem).some(k=>!["tools","recall"].includes(k)))) return undefined;
  if(body["calls"]===undefined && mem===undefined) return {};
  const c=body["calls"]===undefined?{}:body["calls"];
  if (!record(c) || Object.keys(c).some(k=>!["enabled","targets","default","self_calls","max_per_turn"].includes(k))) return undefined;
  const {targets}=c;
  if (targets!==undefined && (!array(targets) || targets.some(t=>!record(t) || Object.keys(t).some(k=>k!=="agent" && k!=="preset") || (t["preset"]!==undefined && !presets(t["agent"]).some(p=>p.id===t["preset"]))))) return undefined;
  const selected=(id:string)=>array(targets)?targets.filter(record).find(t=>t["agent"]===id)?.["preset"]:undefined;
  return {rules:{codex_preset:selected("codex"),antigravity_preset:selected("antigravity"),claude_preset:selected("claude-code"),memory_tools:record(mem)?mem["tools"]:undefined,memory_recall:record(mem)?mem["recall"]:undefined,enabled:c["enabled"],targets:array(targets)?targets.filter(record).map(t=>t["agent"]):undefined,
    preferred:c["default"],self_calls:c["self_calls"],per_turn:c["max_per_turn"]}};
}

function view(row:T_SessionPolicy, raw:unknown):Response {
  const list=agentTools(raw);
  if (list == null || !array(list["agents"]) || !record(raw) || !record(raw["agent_catalog"])) return conflict();
  const policies=raw["agent_catalog"]["policies"];
  if (!array(policies) || !policies.filter(record).some(p=>p["provider"]===row.provider && p["revision"]===row.base)) return conflict();
  const base=list["agents"].filter(record).find(a=>a["agent"]===row.provider);
  const defaults=base?.["settings"];
  if (base == null || !record(defaults) || !record(defaults["calls"])) return conflict();
  const calls=defaults["calls"];
  if (!array(calls["targets"]) || typeof calls["max_per_turn"]!=="number") return conflict();
  const rule=row.rules;
  const memory=record(defaults["memory"])?defaults["memory"]:{};
  const overrideMemory=rule?.memory_tools!==undefined || rule?.memory_recall!==undefined ? {tools:rule.memory_tools,recall:rule.memory_recall} : undefined;
  const target=(agent:unknown)=>({agent,preset:agent==="codex"?rule?.codex_preset:agent==="antigravity"?rule?.antigravity_preset:agent==="claude-code"?rule?.claude_preset:undefined});
  // The page saves the entire targets array when even one switch changes.
  // Compare local choices against "Agent default" on both sides, so an
  // inherited model is never serialized as a session choice.
  const available = calls["targets"].filter(record).map(t=>({agent:t["agent"]}));
  const sessionDefaults = {...defaults,calls:{...calls,targets:available}};
  let catalog=list["catalog"];
  if(raw["session_tiers"]===true && record(catalog) && array(catalog["call_targets"])){
    catalog={...catalog,call_targets:catalog["call_targets"].filter(record).map(t=>({...t,presets:presets(t["agent"])}))};
  }
  const targets=available.filter(t=>typeof t.agent==="string" &&
    (rule?.targets===undefined || rule.targets.some(a=>a===t.agent)) && (rule?.self_calls!==false || t.agent!==row.provider)).map(t=>target(t.agent));
  const preferred=rule?.preferred ?? calls["default"];
  const effective={...calls,enabled:calls["enabled"]===true && rule?.enabled!==false,
    default:targets.some(t=>t["agent"]===preferred)?preferred:"auto", targets,
    self_calls:targets.some(t=>t["agent"]===row.provider),
    max_per_turn:Math.min(calls["max_per_turn"],rule?.per_turn??Infinity)};
  return Response.json({session_id:row.session,agent:row.provider,defaults:sessionDefaults,defaults_customized:base["customized"],
    catalog,effective:{...defaults,memory:{tools:rule?.memory_tools??memory["tools"],recall:rule?.memory_recall??memory["recall"]},calls:effective},override:{schema:1,memory:overrideMemory,...(rule != null?{calls:{
      enabled:rule.enabled,targets:rule.targets?.map(target),default:rule.preferred,
      self_calls:rule.self_calls,max_per_turn:rule.per_turn}}:{})}});
}
const conflict=()=>new Response("Check the current tools and worker capabilities.",{status:409});

export class SessionTools {
  #memory=false;
  readonly #saved=new Map<string,T_SessionPolicy>();
  async answer(req:Request,session:string,call:Call):Promise<Response> {
    try{
      const before=this.#saved.get(session);
      const update=req.method==="PUT";
      const fields=update ? translate(await req.json()) : undefined;
      if (update && (fields == null || before == null)) return conflict();
      if(update && fields != null && record(fields["rules"]) && (fields["rules"]["memory_tools"]===true || fields["rules"]["memory_recall"]===true) && !this.#memory) return conflict();
      const change=update && before != null ? {session,revision:before.revision,base:before.base,provider:before.provider,...fields}:undefined;
      const reply=await call("/v1/session-tools",{method:"POST",signal:req.signal,
        headers:{"content-type":"application/json"},body:JSON.stringify({session,change})});
      if(!reply.ok) return update && (reply.status===409 || reply.status===428) ? await refused("Tools",reply,{place:"tools",of:session}) : reply;
      const row=decodeSessionPolicy(await reply.json());
      if(row instanceof Refusal || row.session!==session || (before != null && row.revision<before.revision) ||
        (change != null && row.revision!==change.revision+1)) return conflict();
      const projects=await call("/v1/projects",{signal:req.signal});
      if(!projects.ok) return conflict();
      const raw:unknown=await projects.json();
      this.#memory=record(raw) && raw["session_memory"]===true;
      const result=view(row,raw);
      if(result.ok && row.revision >= (this.#saved.get(session)?.revision??0)) this.#saved.set(session,row);
      return result;
    }catch(error){
      if(error instanceof NotSaved) throw error;
      return new Response("Tools unconfirmed. Check this session.",{status:503});
    }
  }
}
