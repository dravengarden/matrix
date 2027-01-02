import { array, record } from "../crates/service/contract.generated.ts";
import type { T_ShownFile } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

interface Tab {
  path: string;
  pinned: boolean;
}
interface Value {
  mode: string;
  tabs: Tab[];
  active?: string;
  open_revision?: number;
  reveal_revision?: number;
  reveal?: Json;
  positions: Json;
  progress: Json;
  remote_selected: boolean;
  remote_review?: Json | null;
  bindings?: string[];
  comparison?: string;
  directory?: string | null;
}

function mutate(value: Value, name: unknown, args: Json): boolean {
  const path = args["path"];
  const tabs = value.tabs;
  const revision = args["revision"];
  const line = args["line"];
  const context = args["context"];
  switch (name) {
    case "open": {
      if (
        typeof path !== "string" ||
        path === "" ||
        (line != null &&
          (args["reveal"] !== true ||
            typeof line !== "number" ||
            !Number.isInteger(line) ||
            line < 1 ||
            line > 4294967295))
      )
        return false;
      if (!tabs.some((t) => t.path === path)) tabs.push({ path, pinned: false });
      if (tabs.length > 12)
        tabs.splice(
          Math.max(
            0,
            tabs.findIndex((t) => !t.pinned),
          ),
          1,
        );
      value.mode = "files";
      value.active = path;
      value.open_revision = (value.open_revision ?? 0) + 1;
      if (args["reveal"] === true) {
        value.remote_selected = false;
        value.reveal_revision = (value.reveal_revision ?? 0) + 1;
        value.reveal = { path, revision: value.reveal_revision, ...(line == null ? {} : { line }) };
      }
      return true;
    }
    case "activate":
      if (path !== null && typeof path !== "string") return false;
      if ((path != null && path !== "") && tabs.some((t) => t.path === path)) value.active = path;
      else delete value.active;
      return true;
    case "close": {
      if (typeof path !== "string") return false;
      value.tabs = tabs.filter((t) => t.path !== path);
      const last = value.tabs.at(-1);
      if (value.active === path) {
        if (last != null) value.active = last.path;
        else delete value.active;
      }
      return true;
    }
    case "setPinned": {
      const pinned = args["pinned"];
      if (typeof path !== "string" || typeof pinned !== "boolean") return false;
      value.tabs = tabs.map((t) => (t.path === path ? { path, pinned } : t));
      return true;
    }
    case "reorder": {
      const paths = args["paths"];
      if (!array(paths) || !paths.every((p) => typeof p === "string")) return false;
      const positions = new Map(paths.map((p, i) => [p, i]));
      tabs.sort(
        (a, b) => (positions.get(a.path) ?? Infinity) - (positions.get(b.path) ?? Infinity),
      );
      return true;
    }
    case "setMode":
      if (args["mode"] !== "files" && args["mode"] !== "git") return false;
      value.mode = args["mode"];
      return true;
    case "setPosition":
      if (
        typeof path !== "string" ||
        typeof line !== "number" ||
        !Number.isFinite(line) ||
        (revision !== null && typeof revision !== "string")
      )
        return false;
      value.positions = {
        ...value.positions,
        [path]: { line: Math.max(1, Math.trunc(line)), ...(revision === null ? {} : { revision }) },
      };
      return true;
    case "markReviewed": {
      const key = args["key"];
      if (typeof key !== "string" || (revision !== null && typeof revision !== "string"))
        return false;
      const progress = { ...value.progress };
      if (revision === null) delete progress[key];
      else progress[key] = revision;
      value.progress = progress;
      return true;
    }
    case "setComparison":
      if (args["comparison"] === null) delete value.comparison;
      else if (typeof args["comparison"] === "string") value.comparison = args["comparison"];
      else return false;
      return true;
    case "setDirectory":
      if (args["inherit"] === true) delete value.directory;
      else if (args["directory"] === null || typeof args["directory"] === "string")
        value.directory = args["directory"];
      else return false;
      return true;
    case "bind":
    case "unbind": {
      if (typeof context !== "string") return false;
      const bindings = new Set(value.bindings);
      if (name === "bind") bindings.add(context);
      else bindings.delete(context);
      if (bindings.size > 0) value.bindings = [...bindings];
      else delete value.bindings;
      return true;
    }
    case "setRemoteReview":
      if (args["binding"] !== null && !record(args["binding"])) return false;
      value.remote_review = args["binding"];
      return true;
    case "selectRemoteReview":
      if (typeof args["selected"] !== "boolean") return false;
      value.remote_selected = args["selected"];
      return true;
    default:
      return false;
  }
}

const CLOSED = "matrix:shown-closed";
const MOST_CLOSED = 200;

// Page-local navigation only. A directory or remote selection grants no
// authority. All reads still resolve the named session on the service.
export class ReviewState {
  readonly #rows = new Map<string, { value: Value; version: number; seen: Set<string> }>();
  readonly #asked = new Map<string, number>();
  readonly #shown = new Map<string, { path: string; revision: number }>();
  readonly #storage: Pick<Storage, "getItem" | "setItem"> | undefined;
  constructor(storage?: Pick<Storage, "getItem" | "setItem">) {
    this.#storage = storage;
  }
  /** The newest wish of each session whose file the person closed here. */
  #closed(): [string, number][] {
    try {
      const kept: unknown = JSON.parse(this.#storage?.getItem(CLOSED) ?? "[]");
      if (!array(kept)) return [];
      return kept.flatMap((row): [string, number][] =>
        array(row) && typeof row[0] === "string" && typeof row[1] === "number"
          ? [[row[0], row[1]]]
          : [],
      );
    } catch {
      return [];
    }
  }
  #close(session: string, path: unknown): void {
    const shown = this.#shown.get(session);
    if (shown === undefined || shown.path !== path) return;
    this.#shown.delete(session);
    const rest = this.#closed().filter(([id]) => id !== session);
    try {
      this.#storage?.setItem(
        CLOSED,
        JSON.stringify([...rest, [session, shown.revision]].slice(-MOST_CLOSED)),
      );
    } catch {
      // Without storage a reload opens it again, and nothing else is lost.
    }
  }
  /** What an agent asked to show, once. What was asked before the first look
   * is open then, but takes nobody away from where they are. */
  asked(session: string, file: T_ShownFile | undefined): Json | undefined {
    if (file === undefined || file.revision <= (this.#asked.get(session) ?? 0)) return;
    if (this.#closed().some(([id, revision]) => id === session && revision >= file.revision)) {
      this.#asked.set(session, file.revision);
      return;
    }
    const patch = this.reveal(session, file.path, file.line, true);
    if (patch !== undefined) {
      this.#asked.set(session, file.revision);
      this.#shown.set(session, { path: file.path, revision: file.revision });
    }
    return patch;
  }
  seed(session: string, files: boolean, file?: T_ShownFile): Json {
    const state = "mobile-review:" + session;
    const row = this.#rows.get(state) ?? {
      value: {
        mode: files ? "files" : "git",
        tabs: [],
        positions: {},
        progress: {},
        remote_selected: false,
      },
      version: 1,
      seen: new Set<string>(),
    };
    this.#rows.set(state, row);
    this.asked(session, file);
    return {
      type: "sync_patch",
      state,
      version: row.version,
      value: row.value,
      confirmed: [],
      resync: true,
    };
  }
  reveal(session: string, path: string, line?: number, agent = false): Json | undefined {
    const state = "mobile-review:" + session;
    const row = this.#rows.get(state);
    if (row == null) return;
    const next = { ...row.value, tabs: [...row.value.tabs], directory: null };
    if (!mutate(next, "open", { path, line, reveal: true })) return;
    if (agent) next.reveal = { ...next.reveal, agent: true };
    row.value = next;
    return { type: "sync_patch", state, version: ++row.version, value: next, confirmed: [] };
  }
  apply(message: Json): Json | undefined {
    const { state, id, name, args } = message;
    if (
      message["type"] !== "sync" ||
      typeof state !== "string" ||
      typeof id !== "string" ||
      id === "" ||
      !record(args)
    )
      return;
    const row = this.#rows.get(state);
    if (row == null) return;
    if (!row.seen.has(id)) {
      const next = { ...row.value, tabs: [...row.value.tabs] };
      if (!mutate(next, name, args)) return;
      row.value = next;
      row.version++;
      row.seen.add(id);
      if (name === "close") this.#close(state.slice("mobile-review:".length), args["path"]);
      if (row.seen.size > 1024) row.seen.delete(row.seen.values().next().value ?? "");
    }
    return { type: "sync_patch", state, version: row.version, value: row.value, confirmed: [id] };
  }
}
