import { isTruthy } from "./truth.ts";
// One tab shows the state of one ledger. After a restore another conversation
// can stand under the same ID, so nothing of the new ledger may join what the
// old one left on the screen or in the copies of this device. The page drops
// all of it and starts anew. Only what the person wrote stays.
import { array, record } from "../crates/service/contract.generated.ts";
import type { Shelf } from "./both.ts";
import { newSession } from "./service.ts";
import type { Json } from "./wire.ts";

const LEDGER = "ledger";
/** The copies in the page's own database are still of the ledger before. */
const DROP = "ledger-drop";
/** Its values after a sign-out and when somebody else signed in. Any other
 *  value is a restored ledger. */
type End = "out" | "other";
const ended = (mark: string | null): End | undefined => mark === "out" || mark === "other" ? mark : undefined;
/** Changes of the list that wait for the service, each over an empty list. */
const WAITING: Readonly<Record<string, unknown>> = {
  title: {}, order: [], "workspace-order": [], folders: { folders: [], placement: {} },
};
/** What the service said, in the shelf of one person. */
const COPIES = ["new", "old", "list-copies", "offers", "recent-list-pages"];
const PERSON = /^(matrix\.joined\.".*"\.)person$/u;
const JOINED = /^matrix\.joined\.(".*")\.ledger-drop$/u;

/** Whether the page may start again by itself once more. The shell counts it
 *  (web/index.html). After two within a minute the page stays as it is, takes
 *  nothing of the new ledger, and waits for a press. */
export function startAgain(): boolean {
  const guard: unknown = Reflect.get(globalThis, "matrixStartAgain");
  return typeof guard !== "function" || Reflect.apply(guard, undefined, []) !== false;
}

interface Store extends Shelf {
  load(key: string): string | null;
  save(key: string, value: string): void;
}

export class PageLedger {
  hasTail?: (session: string) => boolean;
  readonly #store: () => Store;
  readonly #anew: () => void;
  #owner: string | undefined;
  #mark: string | undefined;
  /** Something is shown whose ledger nobody noted. */
  #unmarked = false;
  #left = false;

  /** `store` belongs to the signed-in person and throws while nobody is. */
  constructor(store: () => Store, anew: () => void) {
    this.#store = store;
    this.#anew = anew;
  }

  /** The page is on its way out. Nothing may be sent or taken over. */
  get left(): boolean { return this.#left; }
  get mark(): string | undefined { return this.#mark; }

  /** The copies this device keeps for one person. */
  open(owner: string): void {
    if (this.#owner === owner || this.#left) return;
    this.#owner = owner;
    this.#mark = this.#store().load(LEDGER) ?? undefined;
    this.#unmarked = this.#mark === undefined && isTruthy(this.#rows()?.length);
  }

  /** Whether an answer with this mark may go into the page. */
  learn(mark: string): boolean {
    if (this.#left) return false;
    if (mark === this.#mark) return true;
    if (this.#mark !== undefined || this.#unmarked) {
      this.#leave(mark);
      return false;
    }
    this.#mark = mark;
    this.#save(LEDGER, mark);
    return true;
  }
  /** Another tab may have learned it first. */
  check(): void {
    if (this.#left || this.#owner === undefined || (this.#mark === undefined && !this.#unmarked)) return;
    const stored = this.#store().load(LEDGER);
    if (stored !== null && stored !== this.#mark) this.#leave();
  }

  /** Whether a stored copy belongs to what this tab shows. */
  owns(session: string, mark: unknown): boolean {
    if (!newSession(session)) return true;
    if (this.#left || mark !== this.#mark) return false;
    if (mark === undefined) this.#unmarked = true;
    return true;
  }
  #rows(): readonly Json[] | undefined {
    return this.#store().read("new")?.filter(row => row["matrix_ledger"] === this.#mark);
  }
  /** The saved list without the rows of another ledger. */
  get shelf(): Shelf {
    return {
      read: side => side === "new" ? this.#rows() : this.#store().read(side),
      write: (side, rows) => { if (!this.#left) this.#store().write(side, rows); },
    };
  }

  #leave(mark?: string): void {
    this.#left = true;
    if (mark !== undefined) {
      this.#store().write("new", []);
      this.#save(DROP, "1");
      this.#save(LEDGER, mark);
    }
    this.#anew();
  }
  #save(key: string, value: string): void {
    try { this.#store().save(key, value); } catch { /* The next page asks again. */ }
  }
}

/** What stays of one record in the page's database, or nothing. After a
 *  sign-out nothing of the service stays, whichever session it is of. What the
 *  same person changed and did not send yet goes out after the next sign-in. */
export function remains(name: string, value: unknown, end?: End): unknown {
  const out = end !== undefined;
  const [kind, id = "", state] = name.split(":");
  if (kind === "document" && out) return record(value) && array(value["pending"]) && value["pending"].length === 0 ? undefined : value;
  if (kind === "service") {
    if (out && id === "sessions") return undefined;
    if (end === "out" && id in WAITING && record(value) && array(value["pending"]) && value["pending"].length > 0)
      return { ...value, base: { version: 0, value: WAITING[id] } };
    if (id !== "sessions") return ["title", "order", "folders", "workspace-order", "machines", "drafts", "tails"].includes(id) ? undefined : value;
    return record(value) && array(value["sessions"])
      ? { ...value, known: undefined, sessions: value["sessions"].filter(row => record(row) && !newSession(String(row["id"]))) } : undefined;
  }
  if (kind !== "session" || (!out && !newSession(id))) return value;
  if (state === "tail" || state === "older") return undefined; // `older` was its name for one day.
  if (state !== "queue" && state !== "mobile-review") return value;
  // Texts that have not arrived stay, each with the ledger of its press.
  if (!record(value) || !array(value["pending"]) || value["pending"].length === 0) return undefined;
  return state === "queue" ? { ...value, base: { version: 0, value: { queue: [], drafts: [], inFlight: [] } } } : value;
}

function dropIn(database: IDBDatabase, dataset: string, end: End | undefined): Promise<void> {
  return new Promise((resolve, reject) => {
    const prefix = "cowboy:dataset:" + dataset + ":";
    const transaction = database.transaction("clients", "readwrite");
    transaction.oncomplete = () => resolve();
    transaction.onerror = transaction.onabort = () => reject(transaction.error);
    const rows = transaction.objectStore("clients").openCursor(IDBKeyRange.bound(prefix, prefix + "\uffff"));
    rows.onsuccess = () => {
      const row = rows.result;
      if (row == null) return;
      if(typeof row.key !== "string"){ row.continue(); return; }
      const left = remains(row.key.slice(prefix.length), row.value, end);
      if (left === undefined) row.delete();
      else if (left !== row.value) row.update(left);
      row.continue();
    };
  });
}

/** The sign-in ended. Everything the service gave this device goes now, and
 *  once more before the next page reads it: this one may still be writing.
 *  `person` is who signed in instead, when that is known. */
export function endCopies(person?: string, storage: Storage = localStorage): void {
  dropScreen();
  for (const key of Object.keys(storage)) {
    const shelf = PERSON.exec(key)?.[1];
    if (shelf === undefined) continue;
    // First, so that a full device has room for the mark.
    for (const copy of COPIES) storage.removeItem(shelf + copy);
    const other = (person !== undefined && storage.getItem(key) !== person) || storage.getItem(shelf + DROP) === "other";
    try { storage.setItem(shelf + DROP, other ? "other" : "out"); } catch { /* No storage. */ }
  }
  dropCopies(storage, true)?.catch(() => undefined); // The next page drops what is left.
}

/** Before the page opens its database. Undefined when nothing is to be done. */
export function dropCopies(storage: Storage = localStorage, again = false): Promise<void> | undefined {
  const due = Object.keys(storage).flatMap(key => {
    try {
      const identity: unknown = JSON.parse(String(JSON.parse(JOINED.exec(key)?.[1] ?? "null")));
      return array(identity) && typeof identity[1] === "string" ? [{ key, dataset: identity[1], end: ended(storage.getItem(key)) }] : [];
    } catch { return []; }
  });
  if (due.length === 0) return;
  const left = due.filter(({ end }) => end !== undefined);
  for (const { key } of left)
    for (const copy of COPIES) storage.removeItem(key.slice(0, -DROP.length) + copy);
  if (left.length > 0) dropScreen();
  return new Promise<void>((resolve, reject) => {
    const request = indexedDB.open("shared-utils-sync");
    request.onupgradeneeded = () => request.transaction?.abort();
    request.onerror = () => {
      // The page has never had one.
      if (request.error?.name === "AbortError") { if (!again) for (const { key } of due) storage.removeItem(key); resolve(); }
      else reject(request.error);
    };
    request.onsuccess = () => {
      const database = request.result;
      void (async () => {
        for (const { key, dataset, end } of due) {
          await dropIn(database, dataset, end);
          if (!again) storage.removeItem(key);
        }
      })().then(resolve, reject).finally(() => database.close());
    };
  });
}

/** What else shows the old state and belongs to no database. */
export function dropScreen(): void {
  for (const key of ["cowboy:boot-snapshot", "matrix.undoHistory.v1", "cowboy.undoHistory.v1", "matrix.trashMoves.v1"])
    try { localStorage.removeItem(key); } catch { /* No storage. */ }
  if (typeof caches !== "undefined") void caches.delete("cowboy-boot-snapshot-v1").catch(() => undefined);
}
