// Generated from contract.tsp. Do not edit.
export class Refusal {
  readonly refused: true = true;
}
const refusal = new Refusal();
function record(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw)
    && (Object.getPrototypeOf(raw) === Object.prototype || Object.getPrototypeOf(raw) === null);
}

function array(raw: unknown): raw is readonly unknown[] { return Array.isArray(raw); }

declare const brand: unique symbol;

export type T_Choice = T_Position | null;

export function decodeChoice(raw: unknown): T_Choice | Refusal {
  return raw === null ? null : decodePosition(raw);
}

export type T_Code = number & { readonly [brand]: "Ranking.Code" };

export function isCode(raw: unknown): raw is T_Code {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 65535;
}
export function makeCode(raw: unknown): T_Code | Refusal {
  return isCode(raw) ? raw : refusal;
}

export function decodeCode(raw: unknown): T_Code | Refusal {
  return makeCode(raw);
}

export type T_Command = T_Models | T_Reviewers;

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "models": return decodeModels(raw);
    case "reviewers": return decodeReviewers(raw);
    default: return refusal;
  }
}

export type T_Contract = { readonly state: T_State; readonly command: T_Command };

export function decodeContract(raw: unknown): T_Contract | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["state", "command"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "state")) return refusal;
  const v_state = decodeState(raw["state"]);
  if (v_state instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "command")) return refusal;
  const v_command = decodeCommand(raw["command"]);
  if (v_command instanceof Refusal) return refusal;
  return { state: v_state, command: v_command };
}

export type T_Efforts = readonly T_Code[];

export function decodeEfforts(raw: unknown): T_Efforts | Refusal {
  if (!array(raw) || raw.length > 16) return refusal;
  const values = new Array<T_Code>();
  for (const item of raw) {
    const value = decodeCode(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Item = { readonly family: T_Code; readonly variant: T_Code; readonly effort: T_Code; readonly sameFamily: T_Flag };

export function decodeItem(raw: unknown): T_Item | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["family", "variant", "effort", "sameFamily"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "family")) return refusal;
  const v_family = decodeCode(raw["family"]);
  if (v_family instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "variant")) return refusal;
  const v_variant = decodeCode(raw["variant"]);
  if (v_variant instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "effort")) return refusal;
  const v_effort = decodeCode(raw["effort"]);
  if (v_effort instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "sameFamily")) return refusal;
  const v_sameFamily = decodeFlag(raw["sameFamily"]);
  if (v_sameFamily instanceof Refusal) return refusal;
  return { family: v_family, variant: v_variant, effort: v_effort, sameFamily: v_sameFamily };
}

export type T_Items = readonly T_Item[];

export function decodeItems(raw: unknown): T_Items | Refusal {
  if (!array(raw) || raw.length > 128) return refusal;
  const values = new Array<T_Item>();
  for (const item of raw) {
    const value = decodeItem(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Models = { readonly tag: T_ModelsTag; readonly nowMs: T_Time; readonly items: T_Items; readonly preferred: T_Rows; readonly fallback: T_Rows; readonly context: T_Rows; readonly contextFirst: T_Flag; readonly avoidSame: T_Flag };

export function decodeModels(raw: unknown): T_Models | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "nowMs", "items", "preferred", "fallback", "context", "contextFirst", "avoidSame"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeModelsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeTime(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "items")) return refusal;
  const v_items = decodeItems(raw["items"]);
  if (v_items instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "preferred")) return refusal;
  const v_preferred = decodeRows(raw["preferred"]);
  if (v_preferred instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "fallback")) return refusal;
  const v_fallback = decodeRows(raw["fallback"]);
  if (v_fallback instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "context")) return refusal;
  const v_context = decodeRows(raw["context"]);
  if (v_context instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "contextFirst")) return refusal;
  const v_contextFirst = decodeFlag(raw["contextFirst"]);
  if (v_contextFirst instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "avoidSame")) return refusal;
  const v_avoidSame = decodeFlag(raw["avoidSame"]);
  if (v_avoidSame instanceof Refusal) return refusal;
  return { tag: v_tag, nowMs: v_nowMs, items: v_items, preferred: v_preferred, fallback: v_fallback, context: v_context, contextFirst: v_contextFirst, avoidSame: v_avoidSame };
}

export type T_ModelsTag = "models";

export function decodeModelsTag(raw: unknown): T_ModelsTag | Refusal {
  return raw === "models" ? raw : refusal;
}

export type T_Position = number & { readonly [brand]: "Ranking.Position" };

export function isPosition(raw: unknown): raw is T_Position {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 127;
}
export function makePosition(raw: unknown): T_Position | Refusal {
  return isPosition(raw) ? raw : refusal;
}

export function decodePosition(raw: unknown): T_Position | Refusal {
  return makePosition(raw);
}

export type T_Reviewers = { readonly tag: T_ReviewersTag; readonly nowMs: T_Time; readonly items: T_Items; readonly preferred: T_Rows; readonly fallback: T_Rows };

export function decodeReviewers(raw: unknown): T_Reviewers | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "nowMs", "items", "preferred", "fallback"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeReviewersTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeTime(raw["nowMs"]);
  if (v_nowMs instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "items")) return refusal;
  const v_items = decodeItems(raw["items"]);
  if (v_items instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "preferred")) return refusal;
  const v_preferred = decodeRows(raw["preferred"]);
  if (v_preferred instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "fallback")) return refusal;
  const v_fallback = decodeRows(raw["fallback"]);
  if (v_fallback instanceof Refusal) return refusal;
  return { tag: v_tag, nowMs: v_nowMs, items: v_items, preferred: v_preferred, fallback: v_fallback };
}

export type T_ReviewersTag = "reviewers";

export function decodeReviewersTag(raw: unknown): T_ReviewersTag | Refusal {
  return raw === "reviewers" ? raw : refusal;
}

export type T_Row = { readonly family: T_Code; readonly variant?: T_Code; readonly efforts: T_Efforts };

export function decodeRow(raw: unknown): T_Row | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["family", "variant", "efforts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "family")) return refusal;
  const v_family = decodeCode(raw["family"]);
  if (v_family instanceof Refusal) return refusal;
  const v_variant = Object.hasOwn(raw, "variant") ? decodeCode(raw["variant"]) : undefined;
  if (v_variant instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "efforts")) return refusal;
  const v_efforts = decodeEfforts(raw["efforts"]);
  if (v_efforts instanceof Refusal) return refusal;
  return { family: v_family, ...(v_variant === undefined ? {} : { variant: v_variant }), efforts: v_efforts };
}

export type T_Rows = readonly T_Row[];

export function decodeRows(raw: unknown): T_Rows | Refusal {
  if (!array(raw) || raw.length > 64) return refusal;
  const values = new Array<T_Row>();
  for (const item of raw) {
    const value = decodeRow(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_State = { readonly choice: T_Choice };

export function decodeState(raw: unknown): T_State | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["choice"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "choice")) return refusal;
  const v_choice = decodeChoice(raw["choice"]);
  if (v_choice instanceof Refusal) return refusal;
  return { choice: v_choice };
}

export type T_Time = number & { readonly [brand]: "Ranking.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}
