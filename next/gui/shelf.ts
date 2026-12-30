// Store the two lists in the GUI's existing identity boundary. The second
// sign-in can expire without changing the owner of local pending work.
import { array, record } from "../crates/service/contract.generated.ts";
import { owner, type Shelf, type Side } from "./both.ts";
import type { Json } from "./wire.ts";

export class Saved implements Shelf {
  readonly #store: Pick<Storage, "getItem" | "setItem">;
  readonly #prefix: string;
  constructor(store: Pick<Storage, "getItem" | "setItem">, identity: string) {
    this.#store = store;
    this.#prefix = "matrix.joined." + JSON.stringify(identity) + ".";
  }
  load(key: string): string | null {
    return this.#store.getItem(this.#prefix + key);
  }
  save(key: string, value: string): void {
    this.#store.setItem(this.#prefix + key, value);
  }
  read(side: Side): readonly Json[] | undefined {
    const text = this.load(side);
    if (text === null) return undefined;
    const rows: unknown = JSON.parse(text);
    if (
      !array(rows) ||
      !rows.every(record) ||
      rows.some(
        (row) => typeof row["id"] !== "string" || row["id"] === "" || owner(row["id"]) !== side,
      )
    )
      throw new Error("Cannot restore the session list.");
    return rows;
  }
  write(side: Side, rows: readonly Json[]): void {
    try {
      this.save(side, JSON.stringify(rows));
    } catch {
      /* Cache only. Keep the connected side and its live list. */
    }
  }
}

export type Access = "signed-out" | "ready" | "away";
export function access(saved: Saved, raw: unknown, now: number): Access {
  if (raw === null) return "signed-out";
  if (
    !record(raw) ||
    typeof raw["person"] !== "string" ||
    raw["person"] === "" ||
    typeof raw["expires_ms"] !== "number" ||
    !Number.isSafeInteger(raw["expires_ms"])
  )
    return "away";
  if (raw["expires_ms"] <= now) return "signed-out";
  const bound = saved.load("person");
  if (bound === null) {
    try {
      saved.save("person", raw["person"]);
    } catch {
      return "away";
    } // Never open a new identity without its durable binding.
  } else if (bound !== raw["person"]) return "away";
  return "ready";
}
