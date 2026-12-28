// The page keeps folders and both orders of its session list as shared states:
// it shows a change at once and sends it under one ID. The service keeps that ID
// with the change, so asking for its receipt again never changes anything twice.
import {
  decodeFolderAsk,
  decodeFolders,
  record,
  Refusal,
  type T_FolderAsk,
  type T_Folders,
} from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";
import { LATER } from "./held.ts";
import type { Json } from "./wire.ts";

const STATES = ["folders", "order", "workspace-order"] as const;
/** Whether the message changes the arrangement of the list, not one session. */
export const arranges = (message: Json): boolean =>
  message["type"] === "sync" && STATES.some((state) => state === message["state"]);

/** Only what is given: the page says "no parent" with null. */
const given = (fields: Json): Json =>
  Object.fromEntries(
    Object.entries(fields).filter(([, v]) => v !== null && v !== undefined && v !== ""),
  );

function settings(values: Json): Json[] {
  return Object.entries(values).map(([field, value]) =>
    value === null ? { field } : { field, value },
  );
}

function ask(message: Json, enabled: boolean): T_FolderAsk | undefined {
  const { state, name, id } = message;
  const args = record(message["args"]) ? message["args"] : {};
  const { parent, project, folder, order, session_ids: sessions } = args;
  let change: Json | undefined;
  if (state === "order" && name === "reorder") change = { tag: "sort_sessions", order };
  if (state === "workspace-order" && name === "reorder") change = { tag: "sort_rows", order };
  if (state === "folders") {
    const target = { id: args["id"] };
    switch (name) {
      case "create": {
        const defaults = args["defaults"];
        if (defaults !== undefined && !record(defaults)) return undefined;
        const values = defaults === undefined ? [] : settings(defaults);
        if (!enabled && values.length > 0) return undefined;
        change = { tag: "create", ...target, name: args["name"], ...given({ parent, project }),
          ...(values.length ? { defaults: values } : {}) };
        break;
      }
      case "defaults":
        if (!enabled || !record(args["values"])) return undefined;
        change = { tag: "defaults", ...target, values: settings(args["values"]), inherit: args["inherit"] ?? [] };
        break;
      case "rename":
        change = { tag: "rename", ...target, name: args["name"] };
        break;
      case "move":
        change = { tag: "move", ...target, ...given({ parent }) };
        break;
      case "reorder":
        change = { tag: "sort", order, ...given({ parent }) };
        break;
      case "bind":
        change = { tag: "bind", ...target, ...given({ project }) };
        break;
      case "place":
        change = { tag: "file", sessions, ...given({ folder }) };
        break;
      case "remove":
        change = { tag: "remove", ...target };
        break;
      default:
        break;
    }
  }
  const asked = decodeFolderAsk({ operation: id, change });
  return asked instanceof Refusal ? undefined : asked;
}

/** One shared state of the page, all at the revision of the service. */
function patches(now: T_Folders, confirmed?: { state: unknown; id: string }, resync = false) {
  const values: Record<(typeof STATES)[number], unknown> = {
    folders: {
      folders: now.folders.map(({ id, name, parent, project, defaults }, position) => ({
        id,
        name,
        parent: parent ?? null,
        position,
        ...(defaults === undefined ? {} : {
          defaults: Object.fromEntries(defaults.map(({ field, value }) => [field, value ?? null])),
        }),
        project: project ?? null,
      })),
      placement: Object.fromEntries(now.places.map((p) => [p.session, p.folder ?? ""])),
    },
    order: now.sessions,
    "workspace-order": now.rows,
  };
  return STATES.map((state) => ({
    type: "sync_patch",
    state,
    version: now.revision + 1,
    value: values[state],
    confirmed: confirmed?.state === state ? [confirmed.id] : [],
    ...(resync ? { resync } : {}),
  }));
}

export class Folders {
  readonly #service: Service;
  readonly #send: (message: Json) => void;
  #detach = false;
  #defaults = false;
  #offered = false;
  #known: T_Folders | undefined;
  #last: Promise<unknown> = Promise.resolve();

  constructor(service: Service, send: (message: Json) => void) {
    this.#service = service;
    this.#send = send;
  }

  /** The start of a line. Without an answer the page keeps what it last knew. */
  async open(offers: unknown): Promise<readonly Json[]> {
    this.#detach = record(offers) && offers["sidebar_detach"] === true;
    this.#defaults = record(offers) && offers["folder_defaults"] === true;
    this.#offered = record(offers) && offers["folders"] === true;
    this.#known = undefined;
    if (!this.#offered) {
      const empty = decodeFolders({ revision: 0, folders: [], places: [], sessions: [], rows: [] });
      if (empty instanceof Refusal) throw new Error(empty.field);
      return patches(empty, undefined, true);
    }
    this.#known = await this.#service.folders();
    return this.#known === undefined ? [] : patches(this.#known, undefined, true);
  }

  detached(session: string): boolean {
    return this.#detach && this.#known?.detached?.some((id) => id === session) === true;
  }

  async detach(session: string, body: unknown): Promise<Response> {
    if (!this.#offered || !this.#detach) return new Response(LATER, { status: 409 });
    if (!record(body) || typeof body["detached"] !== "boolean" || Object.keys(body).length !== 1)
      return new Response("Invalid sidebar change.", { status: 400 });
    const asked = decodeFolderAsk({
      operation: "d-" + crypto.randomUUID(),
      change: { tag: "sidebar_detach", session, detached: body["detached"] },
    });
    if (asked instanceof Refusal) return new Response("Invalid session.", { status: 400 });
    const answer = await this.#service.arrange(asked);
    if (answer.tag !== "ok") return new Response("Sidebar change unconfirmed.", { status: 409 });
    if (!this.#known || answer.folders.revision >= this.#known.revision) {
      this.#known = answer.folders;
      for (const patch of patches(answer.folders)) this.#send(patch);
    }
    return new Response(null, { status: 204 });
  }

  /** What another device changed. */
  async read(): Promise<void> {
    if (!this.#offered) return;
    const now = await this.#service.folders();
    // The first answer of this line, and one from an earlier copy of the ledger, replace all.
    if (now === undefined || now.revision === this.#known?.revision) return;
    const older = this.#known === undefined || now.revision < this.#known.revision;
    this.#known = now;
    for (const patch of patches(now, undefined, older)) this.#send(patch);
  }

  /** Puts a new session into its folder, once under the ID of its creation. */
  async file(creation: string, session: string, folder: string): Promise<boolean> {
    const asked = decodeFolderAsk({
      operation: "f-" + creation,
      change: { tag: "file", sessions: [session], folder },
    });
    if (asked instanceof Refusal) return false;
    let answer = await this.#service.arrange(asked);
    if (answer.tag === "unknown") answer = await this.#service.arrange(asked);
    return answer.tag === "ok";
  }

  /** One after the other: a session goes into the folder made just before. */
  receive(message: Json): Promise<void> {
    const run = this.#last.then(() => this.#change(message));
    this.#last = run.catch(() => undefined);
    return run;
  }

  async #change(message: Json): Promise<void> {
    const id = message["id"];
    if (typeof id !== "string") return;
    if (!this.#offered) return this.#refuse(id, LATER);
    const asked = ask(message, this.#defaults);
    if (asked === undefined) return this.#refuse(id, "This change is not possible here.");
    let answer = await this.#service.arrange(asked);
    // The first answer was lost. This asks for the same receipt again.
    if (answer.tag === "unknown") answer = await this.#service.arrange(asked);
    if (answer.tag === "ok") {
      if (this.#known === undefined || answer.folders.revision >= this.#known.revision)
        this.#known = answer.folders;
      for (const patch of patches(this.#known, { state: message["state"], id })) this.#send(patch);
      return;
    }
    this.#refuse(
      id,
      answer.tag === "refused"
        ? answer.reason
        : "Not confirmed. Look at the list before you try again.",
    );
    if (answer.tag === "unknown") await this.read();
  }

  /** The page then takes its early display of this one change back. */
  #refuse(id: string, reason: string): void {
    this.#send({
      type: "command_result",
      session_id: "",
      cmid: id,
      outcome: "rejected",
      message: reason,
    });
    this.#send({ type: "error", message: reason });
  }
}
