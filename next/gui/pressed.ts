// The order of a person's presses. A message can leave this device long
// after its press. It then names the last Pause or Stop this tab knew at
// that moment, so the service lets a later one win and the text waits.
import { array } from "../crates/service/contract.generated.ts";
import { validMark } from "./holds.ts";

type Mark = string;
type Store = Pick<Storage, "getItem" | "setItem" | "removeItem">;
const SEEN = "matrix:seen-holds";
const LATE = "matrix:late-presses";
/** Names no hold at all: every hold which still stands is a later one. */
export const NEVER: string = "0".repeat(64);

export class Presses {
  readonly #store: () => Store | undefined;
  readonly #seen: Map<string, Mark>;
  readonly #late: Map<string, Mark>;
  /** How many Stops and Pauses of this page were answered. */
  own = 0;
  #live: { session: string; at: number } | undefined;

  constructor(store: () => Store | undefined = tab) {
    this.#store = store;
    this.#seen = this.#read(SEEN);
    this.#late = this.#read(LATE);
  }

  /** Every read of a session and every answer to an own hold tells one. */
  see(session: string, mark: string | undefined): void {
    if (!validMark(mark) || this.#seen.get(session) === mark) return;
    this.#put(SEEN, this.#seen, session, mark);
  }
  seen(session: string): Mark {
    return this.#seen.get(session) ?? NEVER;
  }
  /** What this tab knew before it connected again. */
  past(): (session: string) => Mark {
    const seen = new Map(this.#seen);
    return session => seen.get(session) ?? NEVER;
  }

  /** The person sends while the service can be reached. */
  live(session: string): void {
    this.#live = { session, at: Date.now() };
  }
  wasLive(session: string): boolean {
    return this.#live?.session === session && Date.now() - this.#live.at < 5000;
  }

  keep(session: string, operation: string, mark: Mark): void {
    const key = JSON.stringify([session, operation]);
    // The first word counts. A later one could already know the later hold.
    if (!this.#late.has(key)) this.#put(LATE, this.#late, key, mark);
  }
  of(session: string, operation: string): Mark | undefined {
    return this.#late.get(JSON.stringify([session, operation]));
  }

  forget(): void {
    this.#seen.clear();
    this.#late.clear();
    this.#live = undefined;
    try { for (const key of [SEEN, LATE]) this.#store()?.removeItem(key); } catch { /* No storage. */ }
  }

  #put(name: string, rows: Map<string, Mark>, key: string, mark: Mark): void {
    rows.delete(key);
    rows.set(key, mark);
    for (const old of rows.keys()) if (rows.size > 1000) rows.delete(old);
    try { this.#store()?.setItem(name, JSON.stringify([...rows])); } catch { /* This page still knows. */ }
  }
  #read(name: string): Map<string, Mark> {
    const rows = new Map<string, Mark>();
    try {
      const saved: unknown = JSON.parse(this.#store()?.getItem(name) ?? "[]");
      if (array(saved)) for (const row of saved)
        if (array(row) && typeof row[0] === "string" && validMark(row[1])) rows.set(row[0], row[1]);
    } catch { /* Unknown means NEVER. */ }
    return rows;
  }
}

function tab(): Store | undefined {
  return typeof window === "undefined" ? undefined : window.sessionStorage;
}
