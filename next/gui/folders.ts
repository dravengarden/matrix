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
  type T_FolderPlan,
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
          ...(values.length > 0 ? { defaults: values } : {}) };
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
      folders: now.folders.map(({ id, name, parent, project, defaults, trashed_ms }, position) => ({
        id,
        name,
        parent: parent ?? null,
        position,
        ...(defaults === undefined ? {} : {
          defaults: Object.fromEntries(defaults.map(({ field, value }) => [field, value ?? null])),
        }),
        project: trashed_ms === undefined ? project ?? null : null,
        ...(trashed_ms === undefined ? {} : { trashed_at_ms: trashed_ms }),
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

interface Placeable { readonly session: string; readonly project?: string }

export class Folders {
  readonly #service: Service;
  readonly #send: (message: Json) => void;
  #detach = false;
  #defaults = false;
  #trash = false;
  #offered = false;
  #known: T_Folders | undefined;
  #last: Promise<unknown> = Promise.resolve();

  constructor(service: Service, send: (message: Json) => void) {
    this.#service = service;
    this.#send = send;
  }

  /** The start of a line. Without an answer the page keeps what it last knew. */
  async open(offers: unknown): Promise<readonly Json[]> {
    this.#trash = record(offers) && offers["folder_trash"] === true;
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

  /** The exact moves last published to the page, including the opaque batch IDs. */
  trashSnapshot(): T_Folders | undefined {
    return this.#offered && this.#trash ? this.#known : undefined;
  }

  detached(session: string): boolean {
    return this.#detach && this.#known?.detached?.some((id) => id === session) === true;
  }

  /** Whether the list shows a session in the folder of the one above it. A
   *  session that nobody put into a folder follows it. */
  together(child: Placeable, root: Placeable): boolean {
    const places = this.#known?.places ?? [];
    if (!places.some((p) => p.session === child.session)) return true;
    return this.#folder(child) === this.#folder(root);
  }
  #folder({ session, project }: Placeable): string | undefined {
    const folders = this.#known?.folders ?? [];
    const place = this.#known?.places.find((p) => p.session === session);
    if (place !== undefined && (place.folder === undefined || folders.some((f) => f.id === place.folder))) return place.folder;
    return project === undefined ? undefined
      : folders.find((f) => f.trashed_ms === undefined && f.project === project)?.id;
  }

  trash(id: string, restore: boolean, only = false, receipt?: string, owner?: unknown): Promise<Response> {
    const run = this.#last.then(() => this.#trashChange(id, restore, only, receipt, owner));
    this.#last = run.catch(() => undefined);
    return run;
  }

  async #trashChange(id: string, restore: boolean, only: boolean, receipt?: string, owner?: unknown): Promise<Response> {
    const before = this.#known;
    const folder = before?.folders.find((f) => f.id === id);
    if (!this.#offered || !this.#trash || before == null || folder == null)
      return new Response(LATER, { status: 409 });
    if (restore !== (folder.trashed_ms !== undefined) || (restore && only && (receipt == null || receipt === "")))
      return new Response("The folder changed. Check the list.", { status: 409 });
    const operation = "t-" + crypto.randomUUID();
    const asked = decodeFolderAsk({
      operation,
      change: { id, revision: before.revision, ...(restore
        ? { tag: "folder_restore", ...((receipt != null && receipt !== "") ? { receipt } : {}) }
        : { tag: "folder_trash", only }) },
    });
    if (asked instanceof Refusal) return new Response("Invalid folder.", { status: 400 });
    const answer = await this.#service.arrange(asked);
    if (answer.tag !== "ok") {
      await this.read().catch(() => undefined);
      return new Response(answer.tag === "refused" ? answer.reason : "Not confirmed. Check the list.", { status: 409 });
    }
    const now = answer.folders;
    if (this.#known == null || now.revision >= this.#known.revision) {
      this.#known = now;
      for (const patch of patches(now)) this.#send(patch);
    }
    if (!only || restore) return Response.json({});
    const prior = new Map(before.places.map((p) => [p.session, p.folder]));
    return Response.json({
      folder_id: id, receipt_id: operation, destination: folder.parent ?? null,
      previous_project: folder.project ?? null,
      trashed_at_ms: now.folders.find((f) => f.id === id)?.trashed_ms,
      moved_folders: before.folders.filter((f) => f.parent === id && f.trashed_ms === undefined).map((f) => f.id),
      moved_sessions: now.places.filter((p) => (!prior.has(p.session) || prior.get(p.session) === id) && p.folder !== id)
        .map((p) => ({ session_id: p.session, was_implicit: !prior.has(p.session) })),
      moved_drafts: (now.lifted_drafts ?? []).map((d) => ({ ...d, owner })),
    });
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
    if (this.#known == null || answer.folders.revision >= this.#known.revision) {
      this.#known = answer.folders;
      for (const patch of patches(answer.folders)) this.#send(patch);
    }
    return new Response(null, { status: 204 });
  }

  /** A committed plan is evidence even if the following GET fails. Never
   * hide a newer move or invent a service revision. */
  erased(plan: T_FolderPlan): void {
    const known = this.#known;
    if (known == null || known.revision !== plan.revision) return;
    const ids = new Set(plan.items.map(item => item.id));
    const next = { ...known, folders: known.folders.filter(f => !ids.has(f.id)),
      places: known.places.filter(p => (p.folder == null || p.folder === "") || !ids.has(p.folder)) };
    this.#known = next;
    for (const patch of patches(next, undefined, true)) if (patch.state === "folders") this.#send(patch);
  }

  /** What another device changed. */
  async read(): Promise<void> {
    if (!this.#offered) return;
    const before = this.#known;
    const now = await this.#service.folders();
    if (this.#known !== before && now != null && this.#known != null && now.revision <= this.#known.revision) return;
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
