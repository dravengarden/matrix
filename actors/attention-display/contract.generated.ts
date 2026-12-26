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

export type T_Answer = T_Described | T_Totals;

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "describe": return decodeDescribed(raw);
    case "counts": return decodeTotals(raw);
    default: return refusal;
  }
}

export type T_Choice = { readonly id: T_Label; readonly label: T_Label; readonly kind: T_Label };

export function decodeChoice(raw: unknown): T_Choice | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "label", "kind"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "label")) return refusal;
  const v_label = decodeLabel(raw["label"]);
  if (v_label instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "kind")) return refusal;
  const v_kind = decodeLabel(raw["kind"]);
  if (v_kind instanceof Refusal) return refusal;
  return { id: v_id, label: v_label, kind: v_kind };
}

export type T_Choices = readonly T_Choice[];

export function decodeChoices(raw: unknown): T_Choices | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Choice>();
  for (const item of raw) {
    const value = decodeChoice(item);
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

export type T_Counts = { readonly tag: T_CountsTag; readonly requests: T_Requests };

export function decodeCounts(raw: unknown): T_Counts | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "requests"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeCountsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "requests")) return refusal;
  const v_requests = decodeRequests(raw["requests"]);
  if (v_requests instanceof Refusal) return refusal;
  return { tag: v_tag, requests: v_requests };
}

export type T_CountsTag = "counts";

export function decodeCountsTag(raw: unknown): T_CountsTag | Refusal {
  return raw === "counts" ? raw : refusal;
}

export type T_Describe = { readonly tag: T_DescribeTag; readonly question: T_Flag; readonly title?: T_Label; readonly first?: T_Field; readonly options: T_Options };

export function decodeDescribe(raw: unknown): T_Describe | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "question", "title", "first", "options"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeDescribeTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "question")) return refusal;
  const v_question = decodeFlag(raw["question"]);
  if (v_question instanceof Refusal) return refusal;
  const v_title = Object.hasOwn(raw, "title") ? decodeLabel(raw["title"]) : undefined;
  if (v_title instanceof Refusal) return refusal;
  const v_first = Object.hasOwn(raw, "first") ? decodeField(raw["first"]) : undefined;
  if (v_first instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "options")) return refusal;
  const v_options = decodeOptions(raw["options"]);
  if (v_options instanceof Refusal) return refusal;
  return { tag: v_tag, question: v_question, ...(v_title === undefined ? {} : { title: v_title }), ...(v_first === undefined ? {} : { first: v_first }), options: v_options };
}

export type T_DescribeTag = "describe";

export function decodeDescribeTag(raw: unknown): T_DescribeTag | Refusal {
  return raw === "describe" ? raw : refusal;
}

export type T_Described = { readonly tag: T_DescribeTag; readonly input: T_Metadata };

export function decodeDescribed(raw: unknown): T_Described | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "input"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeDescribeTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "input")) return refusal;
  const v_input = decodeMetadata(raw["input"]);
  if (v_input instanceof Refusal) return refusal;
  return { tag: v_tag, input: v_input };
}

export type T_Fact = T_Describe | T_Counts;

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "describe": return decodeDescribe(raw);
    case "counts": return decodeCounts(raw);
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

export type T_Field = { readonly name: T_Label; readonly value?: T_Label };

export function decodeField(raw: unknown): T_Field | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["name", "value"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "name")) return refusal;
  const v_name = decodeLabel(raw["name"]);
  if (v_name instanceof Refusal) return refusal;
  const v_value = Object.hasOwn(raw, "value") ? decodeLabel(raw["value"]) : undefined;
  if (v_value instanceof Refusal) return refusal;
  return { name: v_name, ...(v_value === undefined ? {} : { value: v_value }) };
}

export type T_Flag = boolean;

export function decodeFlag(raw: unknown): T_Flag | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_Label = string & { readonly [brand]: "AttentionDisplay.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 1048576;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_MaybeFlag = T_Flag | null;

export function decodeMaybeFlag(raw: unknown): T_MaybeFlag | Refusal {
  return raw === null ? null : decodeFlag(raw);
}

export type T_Metadata = { readonly title: T_Title; readonly summary: T_Summary; readonly options: T_Choices };

export function decodeMetadata(raw: unknown): T_Metadata | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["title", "summary", "options"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "title")) return refusal;
  const v_title = decodeTitle(raw["title"]);
  if (v_title instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeSummary(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "options")) return refusal;
  const v_options = decodeChoices(raw["options"]);
  if (v_options instanceof Refusal) return refusal;
  return { title: v_title, summary: v_summary, options: v_options };
}

export type T_Options = readonly T_RawOption[];

export function decodeOptions(raw: unknown): T_Options | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_RawOption>();
  for (const item of raw) {
    const value = decodeRawOption(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_RawOption = { readonly optionId?: T_Label; readonly name?: T_Label; readonly kind?: T_Label };

export function decodeRawOption(raw: unknown): T_RawOption | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["optionId", "name", "kind"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  const v_optionId = Object.hasOwn(raw, "optionId") ? decodeLabel(raw["optionId"]) : undefined;
  if (v_optionId instanceof Refusal) return refusal;
  const v_name = Object.hasOwn(raw, "name") ? decodeLabel(raw["name"]) : undefined;
  if (v_name instanceof Refusal) return refusal;
  const v_kind = Object.hasOwn(raw, "kind") ? decodeLabel(raw["kind"]) : undefined;
  if (v_kind instanceof Refusal) return refusal;
  return { ...(v_optionId === undefined ? {} : { optionId: v_optionId }), ...(v_name === undefined ? {} : { name: v_name }), ...(v_kind === undefined ? {} : { kind: v_kind }) };
}

export type T_Request = { readonly id: T_Label; readonly question: T_MaybeFlag };

export function decodeRequest(raw: unknown): T_Request | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["id", "question"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeLabel(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "question")) return refusal;
  const v_question = decodeMaybeFlag(raw["question"]);
  if (v_question instanceof Refusal) return refusal;
  return { id: v_id, question: v_question };
}

export type T_Requests = readonly T_Request[];

export function decodeRequests(raw: unknown): T_Requests | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Request>();
  for (const item of raw) {
    const value = decodeRequest(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Stats = { readonly approvals: T_Time; readonly questions: T_Time; readonly other: T_Time };

export function decodeStats(raw: unknown): T_Stats | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["approvals", "questions", "other"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "approvals")) return refusal;
  const v_approvals = decodeTime(raw["approvals"]);
  if (v_approvals instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "questions")) return refusal;
  const v_questions = decodeTime(raw["questions"]);
  if (v_questions instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "other")) return refusal;
  const v_other = decodeTime(raw["other"]);
  if (v_other instanceof Refusal) return refusal;
  return { approvals: v_approvals, questions: v_questions, other: v_other };
}

export type T_Summary = string & { readonly [brand]: "AttentionDisplay.Summary" };

export function isSummary(raw: unknown): raw is T_Summary {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 240;
}
export function makeSummary(raw: unknown): T_Summary | Refusal {
  return isSummary(raw) ? raw : refusal;
}

export function decodeSummary(raw: unknown): T_Summary | Refusal {
  return makeSummary(raw);
}

export type T_Time = number & { readonly [brand]: "AttentionDisplay.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}

export type T_Title = string & { readonly [brand]: "AttentionDisplay.Title" };

export function isTitle(raw: unknown): raw is T_Title {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 120;
}
export function makeTitle(raw: unknown): T_Title | Refusal {
  return isTitle(raw) ? raw : refusal;
}

export function decodeTitle(raw: unknown): T_Title | Refusal {
  return makeTitle(raw);
}

export type T_Totals = { readonly tag: T_CountsTag; readonly summary: T_Stats };

export function decodeTotals(raw: unknown): T_Totals | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "summary"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeCountsTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "summary")) return refusal;
  const v_summary = decodeStats(raw["summary"]);
  if (v_summary instanceof Refusal) return refusal;
  return { tag: v_tag, summary: v_summary };
}
