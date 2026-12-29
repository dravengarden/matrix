// Only the original page owns the text and files. Persist fingerprints,
// never a second outbox. A missing proof always leaves the decision manual.
import { record } from "../crates/service/contract.generated.ts";
import { submitKey } from "./reviewSubmit.ts";

const fences = new Map<string, string>();
export function observed(session: string, value: string | null): void {
  fences.delete(session);
  if (value && /^[0-9a-f]{64}$/u.test(value)) fences.set(session, value);
  if (fences.size > 512) fences.delete(fences.keys().next().value ?? "");
}

export function pressed(session: string): { at: number; fence: string } | undefined {
  const fence = fences.get(session);
  return fence ? { at: Date.now(), fence } : undefined;
}

const prefix = "matrix.send-proof.";
const lifetime = 600_000;
export function clean(all = false): void {
  if (all) fences.clear();
  for (let i = localStorage.length - 1; i >= 0; i--) {
    const key = localStorage.key(i);
    if (key?.startsWith(prefix) !== true) continue;
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? "null");
    if (all || !record(value) || typeof value["at"] !== "number" || Date.now() - value["at"] > lifetime)
      localStorage.removeItem(key);
  }
}

type StoragePort = Pick<Storage, "getItem" | "setItem">;
export async function fingerprint(value: unknown): Promise<string> {
  const bytes = new TextEncoder().encode(JSON.stringify(value));
  return btoa(String.fromCharCode(...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))));
}

export async function remember(key: string, field: "press" | "post", value: unknown): Promise<void> {
  if (typeof window === "undefined" || !navigator.locks) return;
  await navigator.locks.request(prefix + key, () => {
    const part = prefix + key + field;
    if (localStorage.getItem(part) === null) {
      clean();
      localStorage.setItem(part, JSON.stringify(value));
    }
  });
}

export type Prompt = { tag: string; operation: string; session: string; text: unknown; front?: boolean; wrap?: unknown };
// Only the page-to-service hop. Provider admission remains with the service.
const ordinary = new Set([
  "codex", "antigravity", "claude", "claude-code", "claude-deepseek", "anthropic",
  "claude-code.anthropic", "claude-code.anthropic.subscription", "matrix-pi-anthropic", "matrix-pi.anthropic",
]);
export type Check = (dataset: string, session: string, operation: string) => Promise<string | undefined>;

// Called under a cross-document lock. Spend before fetch, including on
// page termination or an ambiguous result. Never reconstruct a missing mark.
export async function claim(store: StoragePort, prompt: Prompt, provider: string | undefined,
  check: Check, current: () => boolean, fresh: string | undefined, busy = false): Promise<string | undefined> {
  if (prompt.tag !== "prompt" || prompt.front || prompt.wrap !== undefined ||
    !provider || !ordinary.has(provider)) return;
  const key = submitKey(prompt.session, prompt.operation);
  const read = (field: string): unknown => JSON.parse(store.getItem(prefix + key + field) ?? "null");
  const press = read("press");
  const post = read("post");
  if (!record(press) || !record(post) || typeof press["at"] !== "number" ||
    typeof press["dataset"] !== "string" || typeof press["fence"] !== "string" || press["fence"] !== fresh ||
    typeof press["row"] !== "string" ||
    post["digest"] !== await fingerprint(prompt)) return;
  if (press["row"] !== await check(press["dataset"], prompt.session, prompt.operation)) return;
  const age = Date.now() - press["at"];
  if (age < 0 || age > lifetime || !current() || store.getItem(key) !== (busy ? "2" : "1")) return;
  // A definite busy response continues under the same lock. Never release the mark.
  if (!busy) store.setItem(key, "2");
  return press["fence"];
}

export function locked<T>(key: string, run: () => Promise<T>): Promise<T> {
  return navigator.locks.request(prefix + key, run);
}
