// Joins the old and the new Matrix into the one line the GUI knows.
// A session belongs to one side for good, and its ID says which.
import { array, record } from "../crates/service/contract.generated.ts";
import { namesNew, sessionRefs } from "./paths.ts";
import { listMessage } from "./sessionList.ts";
import { arranges } from "./folders.ts";
import { LATER } from "./held.ts";
import type { Json } from "./wire.ts";

export type Side = "old" | "new";
export const sides: readonly Side[] = ["old", "new"];
/** The new service refuses every other ID, the old server never makes one like this. */
export const owner = (session: string): Side => (session.startsWith("n-") ? "new" : "old");

export const READ_ONLY = "This conversation is read only. Nothing was sent.";
const names = { old: "The old Matrix", new: "The new Matrix" } as const;
export const away = (side: Side): string => `${names[side]} cannot be reached. Nothing was sent.`;

export type Route =
  | { readonly tag: "to"; readonly side: Side }
  | { readonly tag: "refused"; readonly session: string | undefined; readonly reason: string };

/** Exactly one side or none. An unreachable owner is never replaced by the other side.
 *  A page that stands alone has no old side and never speaks of one. */
export function route(message: Json, up: ReadonlySet<Side>, alone = false): Route {
  const named = message["session_id"];
  const state = message["state"];
  const session =
    typeof named === "string"
      ? named
      : typeof state === "string" && state.includes(":")
        ? state.slice(state.indexOf(":") + 1)
        : undefined;
  // The worker assigns this child name. Only the parent is a Matrix address.
  const refs = message["type"] === "cancel_subagent" && session?.startsWith("n-") === true
    ? sessionRefs({ ...message, subagent_session_id: undefined })
    : sessionRefs(message);
  const side = session === undefined ? "old" : owner(session);
  const type = message["type"];
  // Without an old side the list is arranged here. The page keeps a change it could
  // not send and offers it again under the same ID on its next line.
  if (type === "sync" && typeof state === "string" && state.startsWith("mobile-review:n-") &&
      named === undefined && up.has("new")) return {tag:"to",side:"new"};
  if (alone && (arranges(message) || listMessage(message)))
    return up.has("new")
      ? { tag: "to", side: "new" }
      : {
          tag: "refused",
          session: undefined,
          reason: `${names.new} cannot be reached. Your change is kept and goes out when it is back.`,
        };
  if (alone && side === "old")
    return { tag: "refused", session, reason: session === undefined ? LATER : READ_ONLY };
  if (
    (typeof state === "string" && state.startsWith("mobile-review:n-") && named !== undefined) ||
    (typeof state === "string" &&
      state.startsWith("queue:") &&
      named !== undefined &&
      named !== state.slice(6)) ||
    (side === "old" && typeof state === "string" && state.startsWith("queue:n-")) ||
    refs.some((ref) => owner(ref) !== side) ||
    (side === "old" && namesNew(message)) ||
    (type === "new_session" && message["provider"] === "codex") ||
    (side === "new" && named === undefined && !String(state).startsWith("queue:"))
  )
    return {
      tag: "refused",
      session,
      reason: alone
        ? "This action is not possible here. Nothing was sent."
        : "This action cannot be sent across services.",
    };
  if (up.has(side)) return { tag: "to", side };
  // The GUI keeps an unconfirmed text and offers it again under the same ID on its next line.
  const reason =
    message["type"] === "submit"
      ? `${names[side]} cannot be reached. Your text is kept and goes out when it is back.`
      : away(side);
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
  readonly #listed = new Set<Side>();
  readonly #settled = new Set<Side>();
  readonly #up = new Set<Side>();
  readonly #waiting: { side: Side; message: Json }[] = [];
  readonly #shelf: Shelf;
  readonly #send: (message: Json) => void;

  constructor(shelf: Shelf, send: (message: Json) => void) {
    this.#shelf = shelf;
    this.#send = send;
    this.#rows = { old: shelf.read("old") ?? [], new: shelf.read("new") ?? [] };
  }

  #device: readonly Json[] | undefined;
  /** There is no old side: its saved rows stay as copies of this device. */
  deviceOnly(rows: readonly Json[]): void {
    this.#device = rows;
    this.missing("old");
  }

  get up(): ReadonlySet<Side> {
    return this.#up;
  }

  get open(): boolean {
    return sides.every((side) => this.#settled.has(side));
  }

  settled(side: Side): boolean {
    return this.#settled.has(side);
  }

  /** The side did not answer when the line was opened. */
  missing(side: Side): void {
    if (this.#settled.has(side)) return;
    this.#rows[side] = this.#shelf.read(side) ?? [];
    this.#settled.add(side);
    this.#begin();
  }

  receive(side: Side, message: Json): void {
    if (this.#settled.has(side) && !this.#up.has(side)) return;
    const row = message["session"];
    const named = typeof row === "string" ? row : record(row) ? id(row) : message["session_id"];
    const state = message["state"];
    const envelope = message["envelope"];
    const events = message["events"];
    if (
      message["type"] === "snapshot" &&
      (!array(events) || events.some((event) => !record(event) || event["session_id"] !== named))
    )
      return;
    if (
      // An answer without a session is for the arrangement of the list.
      (typeof message["session_id"] === "string" &&
        message["session_id"] !== "" &&
        owner(message["session_id"]) !== side) ||
      (typeof named === "string" && named !== "" && owner(named) !== side) ||
      (record(envelope) &&
        typeof envelope["session_id"] === "string" &&
        owner(envelope["session_id"]) !== side) ||
      (typeof state === "string" && state.startsWith("mobile-review:") && owner(state.slice(14)) !== side) ||
      (typeof state === "string" && state.startsWith("queue:") && owner(state.slice(6)) !== side)
    ) {
      console.warn("matrix: message of the wrong side", side, message["type"]);
      return;
    }
    switch (message["type"]) {
      case "sessions": {
        const rows = message["sessions"];
        if (
          !array(rows) ||
          !rows.every(record) ||
          rows.some((item) => id(item) === "" || owner(id(item)) !== side) ||
          new Set(rows.map(id)).size !== rows.length
        )
          return;
        this.#listed.add(side);
        // Until deletion is supported on the new service, a missing row
        // can only be a failed read. Never turn it into a deletion.
        const present = new Set(rows.map(id));
        const lost =
          side === "old"
            ? []
            : this.#rows.new
                .filter((item) => !present.has(id(item)))
                .map((item) => ({
                  ...item,
                  status: "exited",
                  history_unavailable: "The new Matrix cannot be reached",
                }));
        this.#keep(side, [...rows, ...lost]);
        if (this.open) this.#list();
        return;
      }
      case "session_updated":
        if (!record(row) || id(row) === "") return;
        this.#keep(side, [...this.#rows[side].filter((item) => id(item) !== id(row)), row]);
        break;
      case "session_removed":
        this.#keep(
          side,
          this.#rows[side].filter((item) => id(item) !== named),
        );
        break;
      case "bootstrap_complete":
        if (!this.#listed.has(side) || this.#up.has(side)) return;
        this.#shelf.write(side, this.#rows[side]);
        this.#up.add(side);
        this.#settled.add(side);
        this.#begin();
        return;
      default:
        break;
    }
    if (this.open) this.#send(message);
    else if (message["type"] === "ping") this.#send(message);
    else this.#waiting.push({ side, message });
  }

  #keep(side: Side, rows: readonly Json[]): void {
    this.#rows[side] = rows;
    if (this.#up.has(side)) this.#shelf.write(side, rows);
  }

  #list(): void {
    const sessions = sides.flatMap((side) =>
      side === "old" && this.#device !== undefined
        ? this.#device
        : this.#up.has(side)
          ? this.#rows[side]
          : this.#rows[side].map((row) => ({
              ...row,
              status: "exited",
              history_unavailable: `${names[side]} cannot be reached`,
            })),
    );
    // Rows of the shelf prove nothing about the new side: the GUI must not take
    // this list as an answer for one of its sessions.
    const partial = this.#up.has("new") ? {} : { partial: true };
    this.#send({ type: "sessions", sessions, ...partial });
  }

  #begin(): void {
    if (!this.open) return;
    this.#list();
    for (const { side, message } of this.#waiting.splice(0))
      if (this.#up.has(side)) this.#send(message);
    // Saved rows alone are no connection.
    if (this.#up.size > 0 || this.#device === undefined) this.#send({ type: "bootstrap_complete" });
  }
}
