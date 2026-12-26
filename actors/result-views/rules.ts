import {
  decodeAnswer,
  Refusal,
  type T_Answer,
  type T_Command,
  type T_Pairs,
  type T_Parts,
} from "./contract.generated.ts";

interface Pair {
  readonly key: string;
  readonly json: string;
}
interface Range {
  readonly offset: number;
  readonly next: number | null;
  readonly total: number;
}
interface Data {
  readonly fields: readonly Pair[];
  readonly text?: string;
  readonly partial: boolean;
  readonly stripped?: string;
  readonly omitted?: string;
}

export function encode(fields: readonly Pair[]): string {
  return "{" + fields.map((p) => JSON.stringify(p.key) + ":" + p.json).join(",") + "}";
}

function object(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function stripped(fields: T_Pairs): Pick<Data, "stripped" | "omitted"> | Refusal {
  const keys = new Set<string>();
  const omitted = new Array<string>();
  const keep = new Array<Pair>();
  for (const item of fields) {
    if (keys.has(item.key)) return new Refusal();
    keys.add(item.key);
    const v: unknown = JSON.parse(item.json);
    if (object(v) || Array.isArray(v)) omitted.push(item.key);
    else keep.push(item);
  }
  return omitted.length === 0 ? {} : { stripped: encode(keep), omitted: JSON.stringify(omitted) };
}

// A raw fragment represents a single host-serialized value. Keep its numeric
// spelling and nested key order even when neither would survive JS conversion.
function prepare(parts: T_Parts): Data | Refusal {
  const fields = new Map<string, string>();
  let text: string | undefined;
  let partial = false;
  let trimmed: Pick<Data, "stripped" | "omitted"> = {};
  try {
    for (const part of parts) {
      const key = part.tag === "field" ? part.key : part.tag;
      if (fields.has(key)) return new Refusal();
      switch (part.tag) {
        case "text":
          text = part.value;
          fields.set(key, JSON.stringify(part.value));
          break;
        case "structured": {
          const reduced = stripped(part.fields);
          if (reduced instanceof Refusal) return reduced;
          trimmed = reduced;
          fields.set(key, encode(part.fields));
          break;
        }
        case "field": {
          const value: unknown = JSON.parse(part.json);
          if (
            (key === "text" && typeof value === "string") ||
            (key === "structured" && object(value))
          )
            return new Refusal();
          if (key === "range")
            partial =
              !object(value) ||
              value["offset"] !== 0 ||
              (value["next"] !== null && value["next"] !== undefined);
          fields.set(key, part.json);
          break;
        }
      }
    }
  } catch {
    return new Refusal();
  }
  return {
    fields: [...fields].map(([key, json]) => ({ key, json })),
    partial,
    ...trimmed,
    ...(text === undefined ? {} : { text }),
  };
}

function render(
  data: Data,
  compact: boolean,
  page?: { readonly text: string; readonly range: Range },
): readonly Pair[] {
  const fields = new Map<string, string>(data.fields.map(({ key, json }) => [key, json]));
  if (page !== undefined) {
    fields.set("text", JSON.stringify(page.text));
    fields.set("range", JSON.stringify(page.range));
  }
  const partial =
    page === undefined ? data.partial : page.range.offset !== 0 || page.range.next !== null;
  if (partial && data.stripped !== undefined && data.omitted !== undefined) {
    fields.set("structured", data.stripped);
    fields.set("structured_omitted", data.omitted);
  }
  const out = [...fields].map(([key, json]) => ({ key, json }));
  if (compact) {
    // serde_json's insertion-ordered Map::remove swaps in the last entry.
    for (const key of ["raw_events", "diagnostics", "meta", "headers"]) {
      const at = out.findIndex((p) => p.key === key);
      if (at < 0) continue;
      const last = out.pop();
      if (last !== undefined && at < out.length) out[at] = last;
    }
  }
  return out;
}

function problem(error: string): T_Answer | Refusal {
  return decodeAnswer({ tag: "error", error });
}

export function view(command: T_Command): T_Answer | Refusal {
  const [input] = command.facts;
  if (input === undefined) return new Refusal();
  const { args } = input;
  const start = args.offset ?? 0;
  if (start < 0 || start > 4294967295)
    return problem("invalid_argument: offset must be an integer 0..=4294967295");
  const requested = Math.min(12000, args.chars ?? 1000);
  if (requested < 1) return problem("invalid_argument: chars must be an integer 1..=12000");
  if (args.invalidCompact === true) return problem("invalid_argument: compact must be boolean");
  const compact = args.compact ?? true;
  const data = prepare(input.parts);
  if (data instanceof Refusal) return data;
  if (data.text === undefined)
    return decodeAnswer({ tag: "result", fields: render(data, compact) });
  const chars = Array.from(data.text);
  const total = chars.length;
  if ((args.offset ?? args.chars ?? null) === null && total > requested)
    return problem("text_window_required");
  const offset = Math.min(start, total);
  const maximum = Math.min(total - offset, requested);
  const candidate = (take: number) => {
    const end = offset + take;
    const range = { offset, next: end < total ? end : null, total };
    return {
      tag: "result",
      fields: render(data, compact, { range, text: chars.slice(offset, end).join("") }),
      range,
    };
  };
  const fits = (fields: readonly Pair[]) =>
    new TextEncoder().encode(encode(fields)).length <= 14336;
  const full = candidate(maximum);
  if (maximum <= 1 || fits(full.fields)) return decodeAnswer(full);
  // The full page may include an entire structured result. Only the
  // remaining, partial candidates obey the same omission rules.
  let low = 1,
    high = maximum - 1;
  let best = candidate(1);
  while (low <= high) {
    const mid = low + Math.floor((high - low) / 2);
    const test = candidate(mid);
    if (fits(test.fields)) {
      best = test;
      low = mid + 1;
    } else high = mid - 1;
  }
  return decodeAnswer(best);
}
