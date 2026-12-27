// Temporary additions until the service schema includes resume and progress.
// Use the generated decoders for the envelopes and every shared field.
import {
  decodeStart,
  decodeResponse,
  decodeRequest,
  decodeLookup,
  decodeSummary,
  decodeEntry,
  decodeDetail,
  Refusal,
  type T_Request,
  type T_Response,
  type T_Summary,
  type T_Entry,
  type T_Start,
  type T_Lookup,
} from "../crates/service/contract.generated.ts";

type Start =
  | T_Start
  | {
      readonly tag: "held" | "waiting" | "starting" | "refused";
      readonly reason: string;
    };
export type Summary = Omit<T_Summary, "start"> & {
  readonly start: Start;
  readonly paused?: boolean;
};
export type Entry = Omit<T_Entry, "state"> & {
  readonly state:
    | T_Entry["state"]
    | {
        readonly tag: "sending" | "running" | "ended";
        readonly reason: string;
      };
};
export type Page = {
  readonly tag: "record";
  readonly summary: Summary;
  readonly items: readonly Entry[];
};
export type Request =
  | T_Request
  | (Omit<T_Lookup, "tag"> & { readonly tag: "resume" });
export type Reply =
  | Extract<T_Response, { tag: "error" }>
  | Page
  | { readonly tag: "listing"; readonly sessions: readonly Summary[] }
  | (Omit<Extract<T_Response, { tag: "accepted" }>, "start"> & {
      readonly start?: Start;
    })
  | (Omit<Extract<T_Response, { tag: "lookup_result" }>, "record"> & {
      readonly record: Page;
    });

function object(raw: unknown): raw is Readonly<Record<string, unknown>> {
  return typeof raw === "object" && raw !== null && !Array.isArray(raw);
}
export function request(raw: unknown): Request | Refusal {
  if (!object(raw) || raw["tag"] !== "resume") return decodeRequest(raw);
  const q = decodeLookup({ ...raw, tag: "lookup" });
  return q instanceof Refusal ? q : { ...q, tag: "resume" };
}
function checked<T>(value: T | Refusal): T {
  if (value instanceof Refusal) throw new Error("Unexpected service reply");
  return value;
}
function detail(raw: Readonly<Record<string, unknown>>) {
  if (Object.keys(raw).length !== 2)
    throw new Error("Unexpected progress fields");
  return checked(decodeDetail(raw["reason"]));
}
function start(raw: unknown): Start {
  if (object(raw)) {
    const tag = raw["tag"];
    if (
      tag === "held" ||
      tag === "waiting" ||
      tag === "starting" ||
      tag === "refused"
    )
      return { tag, reason: detail(raw) };
  }
  return checked(decodeStart(raw));
}
function summary(raw: unknown): Summary {
  if (!object(raw)) throw new Error("Missing summary");
  const { paused, ...rest } = raw;
  if (paused !== undefined && typeof paused !== "boolean")
    throw new Error("Invalid pause");
  const base = checked(decodeSummary({ ...rest, start: { tag: "ready" } }));
  return {
    ...base,
    start: start(raw["start"]),
    ...(paused === undefined ? {} : { paused }),
  };
}
function entry(raw: unknown): Entry {
  if (object(raw) && object(raw["state"])) {
    const state = raw["state"],
      tag = state["tag"];
    if (tag === "sending" || tag === "running" || tag === "ended") {
      const base = checked(
        decodeEntry({ ...raw, state: { tag: "kept", reason: "progress" } }),
      );
      return { ...base, state: { tag, reason: detail(state) } };
    }
  }
  return checked(decodeEntry(raw));
}
function rows<T>(raw: unknown, parse: (v: unknown) => T): readonly T[] {
  if (!Array.isArray(raw)) throw new Error("Expected rows");
  const values: readonly unknown[] = raw;
  return values.map(parse);
}
function page(raw: unknown): Page {
  if (!object(raw) || raw["tag"] !== "record")
    throw new Error("Expected history");
  const info = summary(raw["summary"]),
    items = rows(raw["items"], entry);
  checked(
    decodeResponse({
      ...raw,
      summary: plain(info),
      items: items.map((i) => ({
        ...i,
        state: { tag: "kept", reason: "progress" },
      })),
    }),
  );
  return { tag: "record", summary: info, items };
}
function plain(info: Summary) {
  return {
    session: info.session,
    provider: info.provider,
    start: { tag: "ready" },
  };
}
export function reply(raw: unknown): Reply {
  const current = decodeResponse(raw);
  if (!(current instanceof Refusal)) return current;
  if (object(raw)) {
    switch (raw["tag"]) {
      case "record":
        return page(raw);
      case "listing": {
        const sessions = rows(raw["sessions"], summary);
        checked(decodeResponse({ ...raw, sessions: sessions.map(plain) }));
        return { tag: "listing", sessions };
      }
      case "accepted": {
        const base = checked(
          decodeResponse({ ...raw, start: { tag: "ready" } }),
        );
        if (base.tag === "accepted")
          return { ...base, start: start(raw["start"]) };
        break;
      }
      case "lookup_result": {
        const record = page(raw["record"]);
        const base = checked(
          decodeResponse({
            ...raw,
            record: {
              tag: "record",
              summary: plain(record.summary),
              items: [],
            },
          }),
        );
        if (base.tag === "lookup_result") return { ...base, record };
        break;
      }
    }
  }
  throw new Error("Unexpected service reply");
}
