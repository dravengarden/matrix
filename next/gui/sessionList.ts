import { array, record } from "../crates/service/contract.generated.ts";
import { LATER } from "./held.ts";
import type { Change, Changed } from "./manage.ts";
import type { Json } from "./wire.ts";

export function listMessage({ type, state, args }: Json): boolean {
  return (type === "sync" && state === "title" && record(args) && typeof args["session_id"] === "string") || type === "trash_items" ||
    type === "restore_items" || type === "delete_session" || type === "rename_session";
}

type Apply = (session: string, wish: Change, operation?: string) => Promise<Changed>;
type Send = (message: Json) => void;

export class SessionList {
  #rename = false;
  #trash = false;
  #children = false;
  #version = 1;
  #last = Promise.resolve();

  reset(offers: unknown): void {
    this.#rename = record(offers) && offers["rename"] === true;
    this.#children = record(offers) && offers["trash_children"] === true;
    this.#trash = record(offers) && offers["trash"] === true;
  }

  receive(message: Json, known: (session: string) => boolean, apply: Apply, send: Send): Promise<void> {
    const run = this.#last.then(() => this.#change(message, known, apply, send));
    this.#last = run.catch(() => undefined);
    return run;
  }

  async #change(message: Json, known: (session: string) => boolean, apply: Apply, send: Send) {
    const { type, id, name, args, folder_ids, session_ids } = message;
    const sync = type === "sync";
    const refuse = (reason = LATER) => {
      if (sync && typeof id === "string")
        send({ type: "command_result", session_id: "", cmid: id, outcome: "rejected", message: reason });
      send({ type: "error", message: reason });
    };
    const valid = (key: unknown): key is string =>
      typeof key === "string" && key.startsWith("n-") && known(key);
    if (sync || type === "rename_session") {
      const input = sync ? args : message;
      if (!this.#rename || !record(input) || typeof input["session_id"] !== "string" || !input["session_id"].startsWith("n-") ||
          typeof input["title"] !== "string" || (sync && (name !== "rename" || typeof id !== "string" || id === "")))
        return refuse();
      const result = await apply(input["session_id"], { kind: "rename", title: input["title"] },
        sync && typeof id === "string" ? id : undefined);
      if (result.state !== "done") return refuse(result.reason);
      // The stored row carries the title. Retaining a second override here
      // would mask later session_updated messages from other devices.
      if (sync) send({ type: "sync_patch", state: "title", version: ++this.#version,
        value: {}, confirmed: [id], resync: false });
      return;
    }
    const single = type === "delete_session";
    const sessions = single ? [message["session_id"]] : session_ids;
    if (!this.#trash || (!single && (!array(folder_ids) || folder_ids.length > 0)) ||
        !array(sessions) || sessions.length === 0 || sessions.length > 256 || !sessions.every(valid))
      return refuse();
    const kind = type === "restore_items" ? "restore" : "trash";
    for (const session of new Set(sessions)) {
      const result = await apply(session, { kind, ...(kind === "trash" && this.#children ? { children: true } : {}) });
      if (result.state !== "done") return refuse(result.reason);
    }
  }
}
