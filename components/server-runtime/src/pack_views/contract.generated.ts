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

export type T_Answer = { readonly labels: T_ListOfLabels; readonly ratio?: T_Ratio };

export function decodeAnswer(raw: unknown): T_Answer | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["labels", "ratio"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "labels")) return refusal;
  const v_labels = decodeListOfLabels(raw["labels"]);
  if (v_labels instanceof Refusal) return refusal;
  const v_ratio = Object.hasOwn(raw, "ratio") ? decodeRatio(raw["ratio"]) : undefined;
  if (v_ratio instanceof Refusal) return refusal;
  return { labels: v_labels, ...(v_ratio === undefined ? {} : { ratio: v_ratio }) };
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

export type T_Fact = { readonly label: T_Label };

export function decodeFact(raw: unknown): T_Fact | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["label"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "label")) return refusal;
  const v_label = decodeLabel(raw["label"]);
  if (v_label instanceof Refusal) return refusal;
  return { label: v_label };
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

export type T_Label = string & { readonly [brand]: "View.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 200;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_ListOfLabels = readonly T_Label[];

export function decodeListOfLabels(raw: unknown): T_ListOfLabels | Refusal {
  if (!array(raw) || raw.length > 4096) return refusal;
  const values = new Array<T_Label>();
  for (const item of raw) {
    const value = decodeLabel(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Ratio = number & { readonly [brand]: "View.Ratio" };

export function isRatio(raw: unknown): raw is T_Ratio {
  return typeof raw === "number" && Number.isFinite(raw);
}
export function makeRatio(raw: unknown): T_Ratio | Refusal {
  return isRatio(raw) ? raw : refusal;
}

export function decodeRatio(raw: unknown): T_Ratio | Refusal {
  return makeRatio(raw);
}

export type T_Time = number & { readonly [brand]: "View.Time" };

export function isTime(raw: unknown): raw is T_Time {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 9007199254740991;
}
export function makeTime(raw: unknown): T_Time | Refusal {
  return isTime(raw) ? raw : refusal;
}

export function decodeTime(raw: unknown): T_Time | Refusal {
  return makeTime(raw);
}
