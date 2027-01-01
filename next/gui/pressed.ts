// What a person knew of the queue's holds when they pressed Send. The page
// stores it with the text and its number before anything leaves the device.
// Nobody asks again later: a repeat after a cut, a reload or a refusal carries
// the same values, and the service alone compares them with its own order.
import { array, record } from "../crates/service/contract.generated.ts";
import { validMark } from "./holds.ts";
import type { Json } from "./wire.ts";

type Store = Pick<Storage, "getItem" | "setItem" | "removeItem">;
const SEEN = "matrix:seen-holds";
const OWN = "matrix:own-holds";
/** Stands for the ledger of a conversation when nobody can name it. */
export const NEVER_READ: string = "0".repeat(24);
/** Names no hold at all: whichever still stands is a later one. */
export const NEVER: string = "0".repeat(64);

export interface Press {
  /** Send & pause: only for a paused queue. The page adds it. */
  readonly held?: true;
  /** The last hold this tab had read. */
  readonly pause_mark: string;
  /** The ledger of the conversation on the screen. It stays in the browser. */
  readonly ledger?: string;
  /** The last ones pressed in this browser, answered or not. */
  readonly own_holds?: readonly string[];
}

export class Presses {
  readonly #tab: () => Store | undefined;
  readonly #browser: () => Store | undefined;
  constructor(
    tab: () => Store | undefined = () => (typeof window === "undefined" ? undefined : window.sessionStorage),
    browser: () => Store | undefined = () => (typeof window === "undefined" ? undefined : window.localStorage),
  ) {
    this.#tab = tab;
    this.#browser = browser;
  }

  seen(session: string): string | undefined {
    return this.#read(this.#tab, SEEN).get(session)?.[0];
  }
  /** The page took over a row with this hold. An answer alone is not enough. */
  see(session: string, mark: unknown): void {
    if (validMark(mark)) this.#put(this.#tab, SEEN, session, [mark]);
  }
  /** A Pause or full Stop was pressed here. Its answer can come much later. */
  hold(session: string, operation: string): void {
    this.#put(this.#browser, OWN, session, [...this.#read(this.#browser, OWN).get(session) ?? [], operation].slice(-8));
  }
  press(session: string): Press {
    const own = this.#read(this.#browser, OWN).get(session);
    return {
      pause_mark: this.seen(session) ?? NEVER,
      ...(own != null ? { own_holds: own } : {}),
    };
  }
  forget(): void {
    try {
      this.#tab()?.removeItem(SEEN);
      this.#browser()?.removeItem(OWN);
    } catch { /* No storage. */ }
    this.#memory.clear();
  }

  // Another tab may have written meanwhile, so storage is read each time.
  readonly #memory = new Map<string, Map<string, readonly string[]>>();
  #read(store: () => Store | undefined, name: string): Map<string, readonly string[]> {
    try {
      const saved: unknown = JSON.parse(store()?.getItem(name) ?? "null");
      if (array(saved)) {
        const rows = new Map<string, readonly string[]>();
        for (const row of saved)
          if (array(row) && typeof row[0] === "string" && array(row[1]) && row[1].every(it => typeof it === "string"))
            rows.set(row[0], row[1]);
        return rows;
      }
    } catch { /* This page still knows. */ }
    return new Map(this.#memory.get(name));
  }
  #put(store: () => Store | undefined, name: string, session: string, values: readonly string[]): void {
    const rows = this.#read(store, name);
    rows.delete(session);
    rows.set(session, values);
    for (const old of rows.keys()) if (rows.size > 500) rows.delete(old);
    this.#memory.set(name, rows);
    try { store()?.setItem(name, JSON.stringify([...rows])); } catch { /* This page still knows. */ }
  }
}

/** Where a stored text belongs. An older page kept only the receipt. */
export function pressedAt(value: unknown, receipt?: string | null): string | undefined {
  const kept = receipt?.startsWith("waiting:") === true ? receipt.slice(8) : undefined;
  if (!record(value)) return kept;
  const ledger = value["ledger"];
  if (typeof ledger === "string" && /^[a-f0-9]{24}$/u.test(ledger)) return ledger;
  return (value["pause_mark"] === undefined ? kept : undefined) ?? NEVER_READ;
}

/** A service from before these fields refuses the whole command for them. What
 *  is stored keeps them, so a service that knows them compares them again. */
export function withoutHolds(body: unknown): unknown {
  if (typeof body !== "string") return body;
  let q: unknown;
  try { q = JSON.parse(body); } catch { return body; }
  if (!record(q) || (q["tag"] !== "prompt" && q["tag"] !== "send_draft")) return body;
  const { held: _held, pause_mark: _mark, own_holds: _own, ...rest } = q;
  return JSON.stringify(rest);
}

/** The stored press as fields of the prompt, unchanged. */
export function pressed(value: unknown): Json {
  if (!record(value)) return {};
  const own = value["own_holds"];
  return {
    ...(value["held"] === true ? { held: true } : {}),
    pause_mark: validMark(value["pause_mark"]) ? value["pause_mark"] : NEVER,
    ...(array(own) && own.length > 0 ? { own_holds: own } : {}),
  };
}
