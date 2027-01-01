import { record } from "../crates/service/contract.generated.ts";

// Both reads are observations only. Neither can change page state. Include
// reading the body in the race, since even a successful header can stall.
export async function readIdentity(
  network: (path: string, init: RequestInit) => Promise<Response>, signal: AbortSignal, parallel: boolean, delay = 3000,
): Promise<unknown> {
  const done = new AbortController();
  const until = AbortSignal.any([signal, done.signal]);
  const read = async (): Promise<unknown> => {
    try {
      const reply = await network("/v1/me", { cache: "no-store", redirect: "error", signal: until });
      if (reply.status === 401) return null;
      const raw: unknown = reply.ok ? await reply.json() : undefined;
      if (record(raw) && typeof raw["person"] === "string" && raw["person"] !== "" &&
          Number.isSafeInteger(raw["expires_ms"])) return raw;
    } catch { /* The other read can still answer. */ }
    return undefined;
  };
  if (!parallel) return read();
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const first = read();
    const slow = Symbol();
    const result = await Promise.race([first, new Promise<typeof slow>(resolve => {
      timer = setTimeout(() => resolve(slow), delay);
    })]);
    if (result !== slow || signal.aborted) return result === slow ? undefined : result;
    const second = read();
    return await Promise.race([
      first.then(value => value === undefined ? second : value),
      second.then(value => value === undefined ? first : value),
    ]);
  } finally {
    clearTimeout(timer);
    done.abort();
  }
}

// The service is single-owner. Some earlier editor drafts are keyed by
// session alone. Do not mount them for a different owner, even after logout.
export function sameOwner(store: Storage, person: string): boolean {
  for (let i = 0; i < store.length; i++) {
    const key = store.key(i);
    if (key?.startsWith("matrix.joined.") === true && key.endsWith(".person") &&
        store.getItem(key) !== person) return false;
  }
  return true;
}
