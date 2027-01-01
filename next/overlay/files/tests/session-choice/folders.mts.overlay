// The arrangement of the session list as the stand-in service keeps it. Only
// what the page cases need: the rules themselves are tested on the service.
type Json = Readonly<Record<string, unknown>>;
interface Folder {
  readonly id: string;
  readonly name: string;
  readonly parent?: string;
  readonly trashed_ms?: number;
  readonly trash_batch?: string;
}

export class Arrangement {
  revision = 0;
  folders: Folder[] = [];
  readonly places = new Map<string, string | undefined>();
  orders: Record<string, unknown> = { sessions: [], rows: [] };
  /** Every change that arrived, once per operation. */
  readonly seen = new Map<unknown, Json>();
  /** The answer to the next change is lost after it was stored. */
  lose = false;
  /** The next change is refused. */
  refuse = false;

  read(): Json {
    return {
      revision: this.revision,
      folders: this.folders,
      places: [...this.places].map(([session, folder]) => ({
        session,
        ...(folder === undefined ? {} : { folder }),
      })),
      ...this.orders,
    };
  }

  change(operation: unknown, asked: Json): Json {
    if (this.seen.has(operation)) return this.read();
    this.seen.set(operation, asked);
    this.revision++;
    const { tag, id, name, parent, folder } = asked;
    const one = (): Folder => {
      const found = this.folders.find((it) => it.id === id);
      if (found === undefined) throw new Error("unknown folder " + String(id));
      return found;
    };
    const put = (next: Folder): void => {
      this.folders = [...this.folders.filter((it) => it.id !== next.id), next];
    };
    const inside = typeof parent === "string" ? { parent } : {};
    if (tag === "create") put({ id: String(id), name: String(name), ...inside });
    if (tag === "folder_trash") put({ ...one(), trashed_ms: Date.now(), trash_batch: String(operation) });
    if (tag === "folder_restore") put({ id: one().id, name: one().name });
    if (tag === "rename") {
      const renamed = { ...one(), name: String(name) };
      this.folders = this.folders.map((it) => (it.id === id ? renamed : it));
    }
    if (tag === "move") put({ id: one().id, name: one().name, ...inside });
    if (tag === "file" && Array.isArray(asked["sessions"]))
      for (const session of asked["sessions"])
        this.places.set(String(session), typeof folder === "string" ? folder : undefined);
    if (tag === "remove") {
      this.folders = this.folders
        .filter((it) => it.id !== id)
        .map((it) => (it.parent === id ? { id: it.id, name: it.name } : it));
      for (const [session, at] of this.places) if (at === id) this.places.set(session, undefined);
    }
    if (tag === "sort_sessions") this.orders = { ...this.orders, sessions: asked["order"] };
    if (tag === "sort_rows") this.orders = { ...this.orders, rows: asked["order"] };
    return this.read();
  }
}
