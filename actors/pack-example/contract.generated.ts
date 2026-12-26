// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
}
const refusal = new Refusal();
function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

declare const brand: unique symbol;

export type T_Command = { readonly nowMs: T_Time };

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["nowMs"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeTime(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  return { nowMs: v_nowMs };
}

export type T_Contract = { readonly state: T_State; readonly command: T_Command; readonly effects: T_Effect };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "command", "effects"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeState(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "command")) return refusal;
  const v_command = decodeCommand(raw["command"]);
  if (v_command instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "effects")) return refusal;
  const v_effects = decodeEffect(raw["effects"]);
  if (v_effects instanceof Refusal) return refusal;
  return { state: v_state, command: v_command, effects: v_effects };
}

export type T_Count = number & { readonly [brand]: "Example.Count" };

export function isCount(raw: unknown): raw is T_Count {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 100;
}
export function makeCount(raw: unknown): T_Count | Refusal {
  return isCount(raw) ? raw : refusal;
}

export function decodeCount(raw: unknown): T_Count | Refusal {
  return makeCount(raw);
}

export type T_Effect = { readonly count: T_Count };

export function decodeEffect(raw: unknown): T_Effect | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["count"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "count")) return refusal;
  const v_count = decodeCount(raw["count"]);
  if (v_count instanceof Refusal) return refusal;
  return { count: v_count };
}

export type T_State = { readonly count: T_Count };

export function decodeState(raw: unknown): T_State | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["count"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "count")) return refusal;
  const v_count = decodeCount(raw["count"]);
  if (v_count instanceof Refusal) return refusal;
  return { count: v_count };
}

export type T_Time = number & { readonly [brand]: "Example.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}
