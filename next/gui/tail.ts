import { isTruthy } from "./truth.ts";
// A tab-local transport cache. Never paint from these bytes. Even an unchanged
// page needs a fresh, authenticated read and a match of all reused events.
import { record } from "../crates/service/contract.generated.ts";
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
  let saved: unknown[] = [];
  let hint: string | undefined;
  try {
    const raw = isTruthy(scope) ? sessionStorage.getItem(key) : undefined;
    const entry = isTruthy(raw) ? strictJson(raw, bound, 10) : undefined;
    if (record(entry) && entry["scope"] === scope && Array.isArray(entry["events"])) {
      const events: unknown[] = entry["events"];
      const first = events[0], last = events.at(-1);
      if (record(first) && record(last) && Number.isSafeInteger(first["position"]) && Number.isSafeInteger(last["position"])) {
        const bytes = new TextEncoder().encode(JSON.stringify(events));
        const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
        hint = String(first["position"]) + "-" + String(last["position"]) + ":" +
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
