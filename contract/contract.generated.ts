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

export type T_Color = "red" | "blue";

export function decodeColor(raw: unknown): T_Color | Refusal {
  return raw === "red" || raw === "blue" ? raw : refusal;
}

export type T_Command = T_Start | T_End;

export function decodeCommand(raw: unknown): T_Command | Refusal {
  if (!record(raw) || !Object.hasOwn(raw, "tag")) return refusal;
  switch (raw["tag"]) {
    case "start": return decodeStart(raw);
    case "end": return decodeEnd(raw);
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

export type T_Counts = Readonly<Record<string, T_Seq>>;

export function decodeCounts(raw: unknown): T_Counts | Refusal {
  if (!record(raw) || Object.keys(raw).length > 2) return refusal;
  const values: Record<string, T_Seq> = {};
  for (const key of Object.keys(raw)) {
    if (Object.hasOwn(Object.prototype, key) || !key.isWellFormed() || Array.from(key).length > 200) return refusal;
    const value = decodeSeq(raw[key]);
    if (value instanceof Refusal) return refusal;
    values[key] = value;
  }
  return values;
}

export type T_Enabled = boolean;

export function decodeEnabled(raw: unknown): T_Enabled | Refusal {
  return typeof raw === "boolean" ? raw : refusal;
}

export type T_End = { readonly tag: T_EndTag };

export function decodeEnd(raw: unknown): T_End | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeEndTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  return { tag: v_tag };
}

export type T_EndTag = "end";

export function decodeEndTag(raw: unknown): T_EndTag | Refusal {
  return raw === "end" ? raw : refusal;
}

export type T_Id = string & { readonly [brand]: "Example.Id" };

export function isId(raw: unknown): raw is T_Id {
  return typeof raw === "string" && raw.length > 0 && raw.length <= 6 && "ab".includes(raw.charAt(0)) && Array.from(raw.slice(1)).every(c => "ab01".includes(c));
}
export function makeId(raw: unknown): T_Id | Refusal {
  return isId(raw) ? raw : refusal;
}

export function decodeId(raw: unknown): T_Id | Refusal {
  return makeId(raw);
}

export type T_Label = string & { readonly [brand]: "Example.Label" };

export function isLabel(raw: unknown): raw is T_Label {
  return typeof raw === "string" && raw.isWellFormed() && Array.from(raw).length <= 4;
}
export function makeLabel(raw: unknown): T_Label | Refusal {
  return isLabel(raw) ? raw : refusal;
}

export function decodeLabel(raw: unknown): T_Label | Refusal {
  return makeLabel(raw);
}

export type T_Labels = readonly T_Note[];

export function decodeLabels(raw: unknown): T_Labels | Refusal {
  if (!array(raw) || raw.length > 3) return refusal;
  const values = new Array<T_Note>();
  for (const item of raw) {
    const value = decodeNote(item);
    if (value instanceof Refusal) return refusal;
    values.push(value);
  }
  return values;
}

export type T_Note = T_Label | null;

export function decodeNote(raw: unknown): T_Note | Refusal {
  return raw === null ? null : decodeLabel(raw);
}

export type T_Seq = number & { readonly [brand]: "Example.Seq" };

export function isSeq(raw: unknown): raw is T_Seq {
  return typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 0 && raw <= 12;
}
export function makeSeq(raw: unknown): T_Seq | Refusal {
  return isSeq(raw) ? raw : refusal;
}

export function decodeSeq(raw: unknown): T_Seq | Refusal {
  return makeSeq(raw);
}

export type T_Start = { readonly tag: T_StartTag; readonly id: T_Id };

export function decodeStart(raw: unknown): T_Start | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["tag", "id"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "tag")) return refusal;
  const v_tag = decodeStartTag(raw["tag"]);
  if (v_tag instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "id")) return refusal;
  const v_id = decodeId(raw["id"]);
  if (v_id instanceof Refusal) return refusal;
  return { tag: v_tag, id: v_id };
}

export type T_StartTag = "start";

export function decodeStartTag(raw: unknown): T_StartTag | Refusal {
  return raw === "start" ? raw : refusal;
}

export type T_State = { readonly seq: T_Seq; readonly total: T_Total; readonly enabled: T_Enabled; readonly color: T_Color; readonly note?: T_Note; readonly labels: T_Labels; readonly counts: T_Counts };

export function decodeState(raw: unknown): T_State | Refusal {
  if (!record(raw)) return refusal;
  const keys: readonly string[] = ["seq", "total", "enabled", "color", "note", "labels", "counts"];
  if (Object.keys(raw).some(k => !keys.includes(k))) return refusal;
  if (!Object.hasOwn(raw, "seq")) return refusal;
  const v_seq = decodeSeq(raw["seq"]);
  if (v_seq instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "total")) return refusal;
  const v_total = decodeTotal(raw["total"]);
  if (v_total instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "enabled")) return refusal;
  const v_enabled = decodeEnabled(raw["enabled"]);
  if (v_enabled instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "color")) return refusal;
  const v_color = decodeColor(raw["color"]);
  if (v_color instanceof Refusal) return refusal;
  const v_note = Object.hasOwn(raw, "note") ? decodeNote(raw["note"]) : undefined;
  if (v_note instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "labels")) return refusal;
  const v_labels = decodeLabels(raw["labels"]);
  if (v_labels instanceof Refusal) return refusal;
  if (!Object.hasOwn(raw, "counts")) return refusal;
  const v_counts = decodeCounts(raw["counts"]);
  if (v_counts instanceof Refusal) return refusal;
  return { seq: v_seq, total: v_total, enabled: v_enabled, color: v_color, ...(v_note === undefined ? {} : { note: v_note }), labels: v_labels, counts: v_counts };
}

export type T_Total = bigint;

export function decodeTotal(raw: unknown): T_Total | Refusal {
  if (typeof raw !== "string" || raw.length > 20 || !/^(?:0|-?[1-9][0-9]*)$/.test(raw)) return refusal;
  const n = BigInt(raw);
  return n >= -9223372036854775808n && n <= 9223372036854775807n ? n : refusal;
}
