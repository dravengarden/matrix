// Generated from contract.tsp. Do not edit.
export * from "./contract.part2.generated.ts";
import { Refusal, record, refusal, type T_HealthTag, decodeHealthTag, type T_Lanes, decodeLanes, type T_Projectors, decodeProjectors, type T_Time, decodeTime, type T_At, decodeAt, type T_Compare, decodeCompare, type T_SeriesQuery, decodeSeriesQuery, type T_Drill, decodeDrill, type T_Overview, decodeOverview, array } from "./contract.part2.generated.ts";


export type T_Health = { readonly tag: T_HealthTag; readonly lanes: T_Lanes; readonly projectors: T_Projectors; readonly emitted: T_Time; readonly dropped: T_Time; readonly oldest: T_At };

export function decodeHealth(raw: unknown): T_Health | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "lanes", "projectors", "emitted", "dropped", "oldest"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeHealthTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "lanes")) return refusal;
  const v_lanes = decodeLanes(raw["lanes"]);
  if (v_lanes instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "projectors")) return refusal;
  const v_projectors = decodeProjectors(raw["projectors"]);
  if (v_projectors instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "emitted")) return refusal;
  const v_emitted = decodeTime(raw["emitted"]);
  if (v_emitted instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "dropped")) return refusal;
  const v_dropped = decodeTime(raw["dropped"]);
  if (v_dropped instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "oldest")) return refusal;
  const v_oldest = decodeAt(raw["oldest"]);
  if (v_oldest instanceof Refusal) return refusal;
  return { tag: v_tag, lanes: v_lanes, projectors: v_projectors, emitted: v_emitted, dropped: v_dropped, oldest: v_oldest };
}

export type T_Fact = T_Compare | T_SeriesQuery | T_Drill | T_Overview | T_Health;

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "compare": return decodeCompare(raw);
    case "metric": return decodeSeriesQuery(raw);
    case "drilldown": return decodeDrill(raw);
    case "overview": return decodeOverview(raw);
    case "health": return decodeHealth(raw);
    default: return refusal;
  }
}

export type T_Facts = readonly T_Fact[];

export function decodeFacts(raw: unknown): T_Facts | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Fact>();
  for (const item of raw) {
    const value = decodeFact(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Command = { readonly nowMs: T_Time; readonly facts: T_Facts };

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["nowMs", "facts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeTime(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "facts")) return refusal;
  const v_facts = decodeFacts(raw["facts"]);
  if (v_facts instanceof Refusal) return refusal;
  return { nowMs: v_nowMs, facts: v_facts };
}

export type T_Contract = { readonly command: T_Command };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["command"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "command")) return refusal;
  const v_command = decodeCommand(raw["command"]);
  if (v_command instanceof Refusal) return refusal;
  return { command: v_command };
}
