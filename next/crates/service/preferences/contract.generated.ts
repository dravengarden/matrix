// Generated from contract.tsp. Do not edit.
export * from "./contract.part1.generated.ts";
import { Refusal, record, refusal, type T_Id, decodeId, type T_SessionPolicy, decodeSessionPolicy } from "./contract.part1.generated.ts";


export type T_ToolRead = { readonly session: T_Id; readonly change?: T_SessionPolicy };

export function decodeToolRead(raw: unknown): T_ToolRead | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["session", "change"];
  for (const k of Object.keys(raw)) if (!keys.includes(k)) return new Refusal(k,"unknown field",raw[k]);
  if (!Object.hasOwn(raw, "session")) return new Refusal("session", "required");
  const v_session = decodeId(raw["session"]);
  if (v_session instanceof Refusal) return v_session.at("session");
  const v_change = Object.hasOwn(raw, "change") ? decodeSessionPolicy(raw["change"]) : undefined;
  if (v_change instanceof Refusal) return v_change.at("change");
  return { session: v_session, ...(v_change === undefined ? {} : { change: v_change }) };
}
