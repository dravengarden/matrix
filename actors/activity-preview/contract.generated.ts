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

export type T_Answer = T_Shown | T_Completed;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "preview": return decodeShown(raw);
    case "summary": return decodeCompleted(raw);
    default: return refusal;
  }
}

export type T_Body = string & { readonly [brand]: "ActivityPreview.Body" };

export function isBody(raw: unknown): raw is T_Body {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1048576;
}
export function makeBody(raw: unknown): T_Body | Refusal {
  return isBody(raw) ? raw : refusal;
}

export function decodeBody(raw: unknown): T_Body | Refusal {
  return makeBody(raw);
}

export type T_Boundary = { readonly tag: T_BoundaryTag; readonly clear: T_Flag };

export function decodeBoundary(raw: unknown): T_Boundary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "clear"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeBoundaryTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "clear")) return refusal;
  const v_clear = decodeFlag(raw["clear"]);
  if (v_clear instanceof Refusal) return refusal;
  return { tag: v_tag, clear: v_clear };
}

export type T_BoundaryTag = "boundary";

export function decodeBoundaryTag(raw: unknown): T_BoundaryTag | Refusal {
  return raw === "boundary" ? raw : refusal;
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

export type T_Completed = { readonly tag: T_SummaryTag; readonly turn: T_MaybeTurn };

export function decodeCompleted(raw: unknown): T_Completed | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "turn"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeSummaryTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "turn")) return refusal;
  const v_turn = decodeMaybeTurn(raw["turn"]);
  if (v_turn instanceof Refusal) return refusal;
  return { tag: v_tag, turn: v_turn };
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

export type T_End = { readonly tag: T_EndTag; readonly reason: T_Body };

export function decodeEnd(raw: unknown): T_End | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "reason"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeEndTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "reason")) return refusal;
  const v_reason = decodeBody(raw["reason"]);
  if (v_reason instanceof Refusal) return refusal;
  return { tag: v_tag, reason: v_reason };
}

export type T_EndTag = "end";

export function decodeEndTag(raw: unknown): T_EndTag | Refusal {
  return raw === "end" ? raw : refusal;
}

export type T_Event = T_Message | T_Tool | T_User | T_End | T_Boundary | T_Other | T_Ignored;

export function decodeEvent(raw: unknown): T_Event | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "message": return decodeMessage(raw);
    case "tool": return decodeTool(raw);
    case "user": return decodeUser(raw);
    case "end": return decodeEnd(raw);
    case "boundary": return decodeBoundary(raw);
    case "other": return decodeOther(raw);
    case "ignored": return decodeIgnored(raw);
    default: return refusal;
  }
}

export type T_Events = readonly T_Event[];

export function decodeEvents(raw: unknown): T_Events | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Event>();
  for (const item of raw) {
    const value = decodeEvent(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Fact = T_Preview | T_Summary;

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "preview": return decodePreview(raw);
    case "summary": return decodeSummary(raw);
    default: return refusal;
  }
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

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Ignored = { readonly tag: T_IgnoredTag };

export function decodeIgnored(raw: unknown): T_Ignored | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeIgnoredTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  return { tag: v_tag };
}

export type T_IgnoredTag = "ignored";

export function decodeIgnoredTag(raw: unknown): T_IgnoredTag | Refusal {
  return raw === "ignored" ? raw : refusal;
}

export type T_Index = number & { readonly [brand]: "ActivityPreview.Index" };

export function isIndex(raw: unknown): raw is T_Index {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 4095;
}
export function makeIndex(raw: unknown): T_Index | Refusal {
  return isIndex(raw) ? raw : refusal;
}

export function decodeIndex(raw: unknown): T_Index | Refusal {
  return makeIndex(raw);
}

export type T_Line = string & { readonly [brand]: "ActivityPreview.Line" };

export function isLine(raw: unknown): raw is T_Line {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 320;
}
export function makeLine(raw: unknown): T_Line | Refusal {
  return isLine(raw) ? raw : refusal;
}

export function decodeLine(raw: unknown): T_Line | Refusal {
  return makeLine(raw);
}

export type T_MaybeTurn = T_Turn | null;

export function decodeMaybeTurn(raw: unknown): T_MaybeTurn | Refusal {
  return raw === null ? null : decodeTurn(raw);
}

export type T_Message = { readonly tag: T_MessageTag; readonly id?: T_Body; readonly text?: T_Body; readonly is_text: T_Flag };

export function decodeMessage(raw: unknown): T_Message | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id", "text", "is_text"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeMessageTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  const v_id = Object.hasOwn(raw, "id") ? decodeBody(raw["id"]) : undefined;
  if (v_id instanceof Refusal) return refusal;
  const v_text = Object.hasOwn(raw, "text") ? decodeBody(raw["text"]) : undefined;
  if (v_text instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "is_text")) return refusal;
  const v_is_text = decodeFlag(raw["is_text"]);
  if (v_is_text instanceof Refusal) return refusal;
  return { tag: v_tag, ...(v_id === undefined ? {} : { id: v_id }), ...(v_text === undefined ? {} : { text: v_text }), is_text: v_is_text };
}

export type T_MessageTag = "message";

export function decodeMessageTag(raw: unknown): T_MessageTag | Refusal {
  return raw === "message" ? raw : refusal;
}

export type T_Other = { readonly tag: T_OtherTag; readonly after: T_Flag };

export function decodeOther(raw: unknown): T_Other | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "after"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeOtherTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "after")) return refusal;
  const v_after = decodeFlag(raw["after"]);
  if (v_after instanceof Refusal) return refusal;
  return { tag: v_tag, after: v_after };
}

export type T_OtherTag = "other";

export function decodeOtherTag(raw: unknown): T_OtherTag | Refusal {
  return raw === "other" ? raw : refusal;
}

export type T_Preview = { readonly tag: T_PreviewTag; readonly events: T_Events };

export function decodePreview(raw: unknown): T_Preview | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "events"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodePreviewTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "events")) return refusal;
  const v_events = decodeEvents(raw["events"]);
  if (v_events instanceof Refusal) return refusal;
  return { tag: v_tag, events: v_events };
}

export type T_PreviewTag = "preview";

export function decodePreviewTag(raw: unknown): T_PreviewTag | Refusal {
  return raw === "preview" ? raw : refusal;
}

export type T_Shown = { readonly tag: T_PreviewTag; readonly text: T_Line };

export function decodeShown(raw: unknown): T_Shown | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "text"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodePreviewTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "text")) return refusal;
  const v_text = decodeLine(raw["text"]);
  if (v_text instanceof Refusal) return refusal;
  return { tag: v_tag, text: v_text };
}

export type T_Summary = { readonly tag: T_SummaryTag; readonly events: T_Events; readonly echo: T_Index; readonly after_answer: T_Flag };

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "events", "echo", "after_answer"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeSummaryTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "events")) return refusal;
  const v_events = decodeEvents(raw["events"]);
  if (v_events instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "echo")) return refusal;
  const v_echo = decodeIndex(raw["echo"]);
  if (v_echo instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "after_answer")) return refusal;
  const v_after_answer = decodeFlag(raw["after_answer"]);
  if (v_after_answer instanceof Refusal) return refusal;
  return { tag: v_tag, events: v_events, echo: v_echo, after_answer: v_after_answer };
}

export type T_SummaryTag = "summary";

export function decodeSummaryTag(raw: unknown): T_SummaryTag | Refusal {
  return raw === "summary" ? raw : refusal;
}

export type T_Time = number & { readonly [brand]: "ActivityPreview.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}

export type T_Tool = { readonly tag: T_ToolTag; readonly update: T_Flag; readonly id?: T_Body; readonly title?: T_Body; readonly after: T_Flag };

export function decodeTool(raw: unknown): T_Tool | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "update", "id", "title", "after"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeToolTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "update")) return refusal;
  const v_update = decodeFlag(raw["update"]);
  if (v_update instanceof Refusal) return refusal;
  const v_id = Object.hasOwn(raw, "id") ? decodeBody(raw["id"]) : undefined;
  if (v_id instanceof Refusal) return refusal;
  const v_title = Object.hasOwn(raw, "title") ? decodeBody(raw["title"]) : undefined;
  if (v_title instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "after")) return refusal;
  const v_after = decodeFlag(raw["after"]);
  if (v_after instanceof Refusal) return refusal;
  return { tag: v_tag, update: v_update, ...(v_id === undefined ? {} : { id: v_id }), ...(v_title === undefined ? {} : { title: v_title }), after: v_after };
}

export type T_ToolTag = "tool";

export function decodeToolTag(raw: unknown): T_ToolTag | Refusal {
  return raw === "tool" ? raw : refusal;
}

export type T_Turn = { readonly stop_reason: T_Body; readonly final_text: T_Body; readonly tool_calls: T_Time };

export function decodeTurn(raw: unknown): T_Turn | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["stop_reason", "final_text", "tool_calls"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "stop_reason")) return refusal;
  const v_stop_reason = decodeBody(raw["stop_reason"]);
  if (v_stop_reason instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "final_text")) return refusal;
  const v_final_text = decodeBody(raw["final_text"]);
  if (v_final_text instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "tool_calls")) return refusal;
  const v_tool_calls = decodeTime(raw["tool_calls"]);
  if (v_tool_calls instanceof Refusal) return refusal;
  return { stop_reason: v_stop_reason, final_text: v_final_text, tool_calls: v_tool_calls };
}

export type T_User = { readonly tag: T_UserTag; readonly cmid?: T_Body; readonly steering: T_Flag };

export function decodeUser(raw: unknown): T_User | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "cmid", "steering"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeUserTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  const v_cmid = Object.hasOwn(raw, "cmid") ? decodeBody(raw["cmid"]) : undefined;
  if (v_cmid instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "steering")) return refusal;
  const v_steering = decodeFlag(raw["steering"]);
  if (v_steering instanceof Refusal) return refusal;
  return { tag: v_tag, ...(v_cmid === undefined ? {} : { cmid: v_cmid }), steering: v_steering };
}

export type T_UserTag = "user";

export function decodeUserTag(raw: unknown): T_UserTag | Refusal {
  return raw === "user" ? raw : refusal;
}
