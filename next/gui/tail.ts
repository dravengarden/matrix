import { isTruthy } from "./truth.ts";
// A tab-local transport cache. Never paint from these bytes. Even an unchanged
// page needs a fresh, authenticated read and a match of all reused events.
import { decodeEvents, decodeTranscript, fromService, record, Refusal, type T_Transcript } from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";

const cache = "matrix.tab-tail.";
const bound = 128 * 1024;
let generation = 0;
export function forgetTail(session?: string): void {
  generation++;
  try {
    for (const key of Object.keys(sessionStorage))
      if (key.startsWith(cache) && ((session == null || session === "") || key === cache + session)) sessionStorage.removeItem(key);
  } catch { /* storage is optional */ }
}

export async function savedTail(session: string, scope: string | undefined): Promise<{
  hint: string | undefined; expand(raw: unknown): unknown; remember(raw: unknown): void;
}> {
  const current = generation;
  const key = cache + session;
  let saved: readonly unknown[] = [];
  let hint: string | undefined;
  try {
    const raw = isTruthy(scope) ? sessionStorage.getItem(key) : undefined;
    const entry = isTruthy(raw) ? strictJson(raw, bound, 10) : undefined;
    if (record(entry) && entry["scope"] === scope) {
      // A previous page may have saved the same fields in wire order.
      // Decode before hashing so both sides use the contract's event order.
      const events = decodeEvents(entry["events"]);
      if (!(events instanceof Refusal) && events.length > 0) {
        const bytes = new TextEncoder().encode(JSON.stringify(events));
        const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
        hint = String(events[0]?.position) + "-" + String(events.at(-1)?.position) + ":" +
          Array.from(digest, b => b.toString(16).padStart(2,"0")).join("");
        saved = events;
      }
    }
  } catch { /* cold read */ }
  return {
    hint,
    expand(raw: unknown): unknown {
      if (!record(raw) || !("reuse" in raw)) return raw;
      const { reuse, events, ...rest } = raw;
      if ((hint == null || hint === "") || typeof reuse !== "number" || !Number.isSafeInteger(reuse) ||
          reuse < 1 || reuse > saved.length || !Array.isArray(events))
        throw new Error("Invalid transcript overlap.");
      const arrived:unknown[]=events;
      return { ...rest, events: [...saved.slice(-reuse), ...arrived] };
    },
    remember(raw: unknown): void {
      if (current !== generation || (scope == null || scope === "") || !record(raw)) return;
      try {
        sessionStorage.removeItem(key);
        const events = raw["events"];
        if (!Array.isArray(events) || events.length === 0 || events.reduce((sum: number, event: unknown) =>
          sum + (record(event) && typeof event["frame"] === "string" ? event["frame"].length : bound), 0) > bound) return;
        const text = JSON.stringify({scope,events});
        if (text.length > bound || new TextEncoder().encode(text).length > bound) return;
        const keys = Object.keys(sessionStorage).filter(k => k.startsWith(cache));
        for(const old of keys.slice(0,Math.max(0,keys.length-3))) sessionStorage.removeItem(old);
        sessionStorage.setItem(key,text);
      } catch { /* full tab store */ }
    },
  };
}

// Expand only within the existing page limits. Literal events and rebuilt
// chunks go through the same contract, position checks and tab-cache digest.
export function expandPieces(raw: unknown): unknown {
  if (!record(raw) || !("pieces" in raw)) return raw;
  const { pieces, worker = "", ...page } = raw;
  if (typeof worker !== "string" || worker.length > 512 || (worker !== "" && !worker.endsWith('"runtime_seq":')))
    throw new Error("Invalid transcript worker prefix");
  if (!Array.isArray(pieces) || pieces.length > 128 || "events" in page || "reuse" in page)
    throw new Error("Invalid transcript pieces");
  const events: unknown[] = [];
  const parts: unknown[] = pieces;
  for (const part of parts) {
    if (!record(part) || !("texts" in part)) {
      if (worker !== "") {
        if (!record(part) || typeof part["frame"] !== "string" || part["frame"].length + worker.length > 4096)
          throw new Error("Invalid transcript frame");
        events.push({ ...part, frame: worker + part["frame"] });
      } else events.push(part);
      continue;
    }
    const { position, seq, left, middle, right, text_first: reversed, texts } = part;
    if (typeof position !== "number" || typeof seq !== "number" || !Number.isSafeInteger(seq) || seq < 0 ||
        typeof left !== "string" || typeof middle !== "string" || typeof right !== "string" ||
        typeof reversed !== "boolean" || !Array.isArray(texts) || texts.length < 2 ||
        events.length + texts.length > 128 || !Number.isSafeInteger(seq + texts.length - 1))
      throw new Error("Invalid transcript run");
    const literals: unknown[] = texts;
    for (const [i, text] of literals.entries()) {
      const number = String(seq + i);
      if (typeof text !== "string" || worker.length + left.length + middle.length + right.length + text.length + number.length > 4096)
        throw new Error("Invalid transcript chunk");
      const frame = reversed ? left + text + middle + number + right : left + number + middle + text + right;
      events.push({ position: position + i, frame: worker + frame });
    }
  }
  return { ...page, events };
}


// Decode both halves under the standard event limits. The caller checks
// every position across the seam before the reader can see the opening.
export function openingScreen(raw: unknown): T_Transcript | undefined {
  if (!record(raw) || !("screen" in raw)) return;
  const parts = raw["screen"];
  if (!Array.isArray(parts) || parts.length !== 2 || Object.keys(raw).length !== 1)
    throw new Error("Invalid opening screen");
  const older = fromService(() => decodeTranscript(expandPieces(parts[0])));
  const latest = fromService(() => decodeTranscript(expandPieces(parts[1])));
  if (older instanceof Refusal || latest instanceof Refusal || older.first !== latest.first ||
      older.last !== latest.last || older.events.length < 1 || older.events.length > 32 ||
      latest.events.length !== 128) throw new Error("Invalid opening packets");
  return { ...latest, events: [...older.events, ...latest.events] };
}
