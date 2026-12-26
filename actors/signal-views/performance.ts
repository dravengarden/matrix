import type {T_Catalog, T_Trace} from "./contract.generated";
import {compare} from "./common";

export const instruments: readonly string[] = [
  "session_switch", "ui_response", "transcript_scrollback", "prompt_input",
  "prompt_long_input", "transcript_stream", "main_thread_stall",
].map(name => "cowboy.client.performance."+name+".duration");
const locks = ["sqlite.lock.hold.duration","sqlite.lock.wait.duration"];

export function catalog(query:T_Catalog):unknown {
  const ids = new Set<string>(query.metric_ids);
  const selected = (id:string) => ids.size === 0 || ids.has(id);
  const operational = query.population === "operational";
  const frontend = query.population === "frontend_latency" || (operational && query.source === "controller_logs");
  const sqlite = query.population === "sqlite" || operational;
  const common = {revision:"1",kind:"delta_histogram",unit:"s",clock:"observation"};
  return {kind:"catalog", rows:[
    ...(frontend ? instruments.filter(selected).map(id => ({
      ...common,id,population:"frontend_latency",source:"frontend_latency",projection_unit:"ms",
      available:query.providers.frontend_latency,operations:["find","series","top","compare"],
      dimensions:["cohort","platform","surface","engine","build"]
    })) : []),
    ...(sqlite ? locks.filter(selected).map(id => ({
      ...common,id,population:"sqlite",source:"sqlite",available:query.providers.controller_logs,
      operations:["top"],dimensions:["pool","fingerprint"],stats:["sum","count"]
    })) : [])
  ],facts:{...query.providers,remote_read:"unsupported",source_clock_alignment:"unavailable"}};
}

// Binding is a per-query equivalence label for an already authorized session,
// correlation key, agent and context generation. Never return it to the caller.
export function spans(facts:T_Trace):unknown {
  const groups = new Map<string,number>();
  const ordered = [...facts.spans].sort(({row:a},{row:b}) => b.observed_ms === a.observed_ms ?
    compare(b.evidence_ref,a.evidence_ref) : b.observed_ms-a.observed_ms);
  return ordered.map(({binding,row}, i) => {
    if (binding === null) return {...row,group:i+1};
    const key = JSON.stringify([row.trace_id,binding,row.session_id,row.agent_no]);
    const group = groups.get(key) ?? i+1;
    groups.set(key,group);
    return {...row,group};
  });
}
