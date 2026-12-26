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

export type T_Answer = T_Window | T_Problem;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "result": return decodeWindow(raw);
    case "error": return decodeProblem(raw);
    default: return refusal;
  }
}

export type T_Body = string & { readonly [brand]: "ResultViews.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1048576;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : refusal;
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_Command = { readonly nowMs: T_Count; readonly facts: T_Facts };

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["nowMs", "facts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "nowMs")) return refusal;
  const v_nowMs = decodeCount(raw["nowMs"]);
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

export type T_Count = number & { readonly [brand]: "ResultViews.Count" };

export function isCount(raw: unknown): raw is T_Count {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeCount(raw: unknown): T_Count | Refusal {
  return isCount(raw) ? raw : refusal;
}

export function decodeCount(raw: unknown): T_Count | Refusal {
  return makeCount(raw);
}

export type T_ErrorTag = "error";

export function decodeErrorTag(raw: unknown): T_ErrorTag | Refusal {
  return raw === "error" ? raw : refusal;
}

export type T_Fact = { readonly args: T_Options; readonly parts: T_Parts };

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["args", "parts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "args")) return refusal;
  const v_args = decodeOptions(raw["args"]);
  if (v_args instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "parts")) return refusal;
  const v_parts = decodeParts(raw["parts"]);
  if (v_parts instanceof Refusal) return refusal;
  return { args: v_args, parts: v_parts };
}

export type T_Facts = readonly T_Fact[];

export function decodeFacts(raw: unknown): T_Facts | Refusal {
  if (!array(raw) || raw.length > 1) return refusal;
  const values = new Array<T_Fact>();
  for (const item of raw) {
    const value = decodeFact(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Field = { readonly tag: T_FieldTag; readonly key: T_Name; readonly json: T_Body };

export function decodeField(raw: unknown): T_Field | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "key", "json"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeFieldTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "key")) return refusal;
  const v_key = decodeName(raw["key"]);
  if (v_key instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "json")) return refusal;
  const v_json = decodeBody(raw["json"]);
  if (v_json instanceof Refusal) return refusal;
  return { tag: v_tag, key: v_key, json: v_json };
}

export type T_FieldTag = "field";

export function decodeFieldTag(raw: unknown): T_FieldTag | Refusal {
  return raw === "field" ? raw : refusal;
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Name = string & { readonly [brand]: "ResultViews.Name" };

export function isName(raw: unknown): raw is T_Name {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 65536;
}
export function makeName(raw: unknown): T_Name | Refusal {
  return isName(raw) ? raw : refusal;
}

export function decodeName(raw: unknown): T_Name | Refusal {
  return makeName(raw);
}

export type T_NumberArg = T_Signed | null;

export function decodeNumberArg(raw: unknown): T_NumberArg | Refusal {
  return raw === null ? null : decodeSigned(raw);
}

export type T_Options = { readonly chars?: T_NumberArg; readonly offset?: T_NumberArg; readonly compact?: T_Switch; readonly invalidCompact?: T_Flag };

export function decodeOptions(raw: unknown): T_Options | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["chars", "offset", "compact", "invalidCompact"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_chars = Object.hasOwn(raw, "chars") ? decodeNumberArg(raw["chars"]) : undefined;
  if (v_chars instanceof Refusal) return refusal;
  const v_offset = Object.hasOwn(raw, "offset") ? decodeNumberArg(raw["offset"]) : undefined;
  if (v_offset instanceof Refusal) return refusal;
  const v_compact = Object.hasOwn(raw, "compact") ? decodeSwitch(raw["compact"]) : undefined;
  if (v_compact instanceof Refusal) return refusal;
  const v_invalidCompact = Object.hasOwn(raw, "invalidCompact") ? decodeFlag(raw["invalidCompact"]) : undefined;
  if (v_invalidCompact instanceof Refusal) return refusal;
  return { ...(v_chars === undefined ? {} : { chars: v_chars }), ...(v_offset === undefined ? {} : { offset: v_offset }), ...(v_compact === undefined ? {} : { compact: v_compact }), ...(v_invalidCompact === undefined ? {} : { invalidCompact: v_invalidCompact }) };
}

export type T_Pair = { readonly key: T_Name; readonly json: T_Body };

export function decodePair(raw: unknown): T_Pair | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["key", "json"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "key")) return refusal;
  const v_key = decodeName(raw["key"]);
  if (v_key instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "json")) return refusal;
  const v_json = decodeBody(raw["json"]);
  if (v_json instanceof Refusal) return refusal;
  return { key: v_key, json: v_json };
}

export type T_Pairs = readonly T_Pair[];

export function decodePairs(raw: unknown): T_Pairs | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Pair>();
  for (const item of raw) {
    const value = decodePair(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Part = T_TextField | T_Structured | T_Field;

export function decodePart(raw: unknown): T_Part | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "text": return decodeTextField(raw);
    case "structured": return decodeStructured(raw);
    case "field": return decodeField(raw);
    default: return refusal;
  }
}

export type T_Parts = readonly T_Part[];

export function decodeParts(raw: unknown): T_Parts | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Part>();
  for (const item of raw) {
    const value = decodePart(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Position = T_Count | null;

export function decodePosition(raw: unknown): T_Position | Refusal {
  return raw === null ? null : decodeCount(raw);
}

export type T_Problem = { readonly tag: T_ErrorTag; readonly error: T_Name };

export function decodeProblem(raw: unknown): T_Problem | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "error"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeErrorTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "error")) return refusal;
  const v_error = decodeName(raw["error"]);
  if (v_error instanceof Refusal) return refusal;
  return { tag: v_tag, error: v_error };
}

export type T_Range = { readonly offset: T_Count; readonly next: T_Position; readonly total: T_Count };

export function decodeRange(raw: unknown): T_Range | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["offset", "next", "total"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "offset")) return refusal;
  const v_offset = decodeCount(raw["offset"]);
  if (v_offset instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "next")) return refusal;
  const v_next = decodePosition(raw["next"]);
  if (v_next instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total")) return refusal;
  const v_total = decodeCount(raw["total"]);
  if (v_total instanceof Refusal) return refusal;
  return { offset: v_offset, next: v_next, total: v_total };
}

export type T_ResultTag = "result";

export function decodeResultTag(raw: unknown): T_ResultTag | Refusal {
  return raw === "result" ? raw : refusal;
}

export type T_Signed = number & { readonly [brand]: "ResultViews.Signed" };

export function isSigned(raw: unknown): raw is T_Signed {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= -9007199254740991 && raw <= 9007199254740991;
}
export function makeSigned(raw: unknown): T_Signed | Refusal {
  return isSigned(raw) ? raw : refusal;
}

export function decodeSigned(raw: unknown): T_Signed | Refusal {
  return makeSigned(raw);
}

export type T_Structured = { readonly tag: T_StructuredTag; readonly fields: T_Pairs };

export function decodeStructured(raw: unknown): T_Structured | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "fields"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeStructuredTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "fields")) return refusal;
  const v_fields = decodePairs(raw["fields"]);
  if (v_fields instanceof Refusal) return refusal;
  return { tag: v_tag, fields: v_fields };
}

export type T_StructuredTag = "structured";

export function decodeStructuredTag(raw: unknown): T_StructuredTag | Refusal {
  return raw === "structured" ? raw : refusal;
}

export type T_Switch = T_Flag | null;

export function decodeSwitch(raw: unknown): T_Switch | Refusal {
  return raw === null ? null : decodeFlag(raw);
}

export type T_TextField = { readonly tag: T_TextTag; readonly value: T_Body };

export function decodeTextField(raw: unknown): T_TextField | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeTextTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "value")) return refusal;
  const v_value = decodeBody(raw["value"]);
  if (v_value instanceof Refusal) return refusal;
  return { tag: v_tag, value: v_value };
}

export type T_TextTag = "text";

export function decodeTextTag(raw: unknown): T_TextTag | Refusal {
  return raw === "text" ? raw : refusal;
}

export type T_Window = { readonly tag: T_ResultTag; readonly fields: T_Pairs; readonly range?: T_Range };

export function decodeWindow(raw: unknown): T_Window | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "fields", "range"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeResultTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "fields")) return refusal;
  const v_fields = decodePairs(raw["fields"]);
  if (v_fields instanceof Refusal) return refusal;
  const v_range = Object.hasOwn(raw, "range") ? decodeRange(raw["range"]) : undefined;
  if (v_range instanceof Refusal) return refusal;
  return { tag: v_tag, fields: v_fields, ...(v_range === undefined ? {} : { range: v_range }) };
}
