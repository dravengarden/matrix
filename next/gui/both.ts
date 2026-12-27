// Joins the old and the new Matrix into the one line the GUI knows.
// A session belongs to one side for good, and its ID says which.
import { array, record } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

export type Side = "old" | "new";
export const sides: readonly Side[] = ["old", "new"];
/** The new service refuses every other ID, the old server never makes one like this. */
export const owner = (session: string): Side => (session.startsWith("n-") ? "new" : "old");

const names = { old: "The old Matrix", new: "The new Matrix" } as const;
export const away = (side: Side): string => `${names[side]} cannot be reached. Nothing was sent.`;

export type Route =
  | { readonly tag: "to"; readonly side: Side }
  | { readonly tag: "refused"; readonly session: string | undefined; readonly reason: string };

const mentionsNew = (value: unknown): boolean => {
  if (typeof value === "string") return value.startsWith("n-");
  if (array(value)) return value.some(mentionsNew);
  return record(value) && Object.entries(value).some(([key, inner]) => key.startsWith("n-") || mentionsNew(inner));
};

/** Exactly one side or none. An unreachable owner is never replaced by the other side. */
export function route(message: Json, up: ReadonlySet<Side>): Route {
  const named = message["session_id"];
  const state = message["state"];
  const session =
    typeof named === "string"
      ? named
      : typeof state === "string" && state.includes(":")
        ? state.slice(state.indexOf(":") + 1)
        : undefined;
  // Titles, order and folders are one document of the old side during the migration.
  if (session === undefined && message["type"] === "sync" && mentionsNew([message["args"]]))
    return { tag: "refused", session, reason: "Not available for sessions of the new Matrix yet." };
  const side = session === undefined ? "old" : owner(session);
  if (up.has(side)) return { tag: "to", side };
  // The GUI keeps an unconfirmed text and offers it again under the same ID on its next line.
  const reason = message["type"] === "submit" ? `${names[side]} cannot be reached. Your text is kept and goes out when it is back.` : away(side);
  return { tag: "refused", session, reason };
}

export interface Shelf {
  read(side: Side): readonly Json[] | undefined;
  write(side: Side, rows: readonly Json[]): void;
}

const id = (row: Json): string => (typeof row["id"] === "string" ? row["id"] : "");

/** One connection of the GUI. A side that is away keeps its last known sessions in the list:
 *  the GUI deletes drafts and saved conversations of every session missing there. */
export class Both {
  readonly #rows: Record<Side, readonly Json[]>;
  readonly #settled = new Set<Side>();
  readonly #up = new Set<Side>();
  readonly #waiting: Json[] = [];
  readonly #shelf: Shelf;
  readonly #send: (message: Json) => void;

  constructor(shelf: Shelf, send: (message: Json) => void) {
    this.#shelf = shelf;
    this.#send = send;
    this.#rows = { old: shelf.read("old") ?? [], new: shelf.read("new") ?? [] };
  }

  get up(): ReadonlySet<Side> {
    return this.#up;
  }

  get open(): boolean {
    return sides.every((side) => this.#settled.has(side));
  }

  /** The side did not answer when the line was opened. */
  missing(side: Side): void {
    if (this.#settled.has(side)) return;
    this.#settled.add(side);
    this.#begin();
  }

  receive(side: Side, message: Json): void {
    const row = message["session"];
    const named = record(row) ? id(row) : message["session_id"];
    if (typeof named === "string" && owner(named) !== side) {
      console.warn("matrix: message of the wrong side", side, message["type"]);
      return;
    }
    switch (message["type"]) {
      case "sessions": {
        const rows = message["sessions"];
        if (!array(rows)) return;
        this.#keep(side, rows.filter(record).filter((item) => owner(id(item)) === side));
        if (this.open) this.#list();
        return;
      }
      case "session_updated":
        if (record(row)) this.#keep(side, [...this.#rows[side].filter((item) => id(item) !== id(row)), row]);
        break;
      case "session_removed":
        this.#keep(side, this.#rows[side].filter((item) => id(item) !== named));
        break;
      case "bootstrap_complete":
        this.#up.add(side);
        this.#settled.add(side);
        this.#begin();
        return;
      default:
        break;
    }
    if (this.open) this.#send(message);
    else if (message["type"] === "ping") this.#send(message);
    else this.#waiting.push(message);
  }

  #keep(side: Side, rows: readonly Json[]): void {
    this.#rows[side] = rows;
    this.#shelf.write(side, rows);
  }

  #list(): void {
    const sessions = sides.flatMap((side) =>
      this.#up.has(side)
        ? this.#rows[side]
        : this.#rows[side].map((row) => ({ ...row, status: "exited", history_unavailable: `${names[side]} cannot be reached` })),
    );
    this.#send({ type: "sessions", sessions });
  }

  #begin(): void {
    if (!this.open) return;
    this.#list();
    for (const message of this.#waiting.splice(0)) this.#send(message);
    this.#send({ type: "bootstrap_complete" });
  }
}
