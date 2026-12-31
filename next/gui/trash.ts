import { nonEmpty } from "./truth.ts";
// Permanent deletion and the waiting time of the Trash. The page asks as it asks
// the old server. A session leaves the list only with the word of the service.
import {
  array,
  decodeTrashAsk,
  record,
  Refusal,
  type T_Folders,
  type T_FolderPlan,
  type T_TrashFolder,
  type T_GoneItem,
  type T_Summary,
  type T_TrashAsk,
  decodeTrashItems,
  type T_TrashItems,
  type T_TrashState,
} from "../crates/service/contract.generated.ts";
import { draftState, question as asked, type Question, type Shelf } from "./question.ts";
import type { Service } from "./service.ts";
import type { Json } from "./wire.ts";

export type Shelved =
  | { readonly tag: "ok"; readonly state: T_TrashState }
  | { readonly tag: "refused"; readonly reason: string }
  | { readonly tag: "unknown" };

/** One plan is one commit of the service. */
const AT_ONCE = 1000;
/** Later than this the page may have given up on its plan already. */
const PATIENCE_MS = 8000;
const no = (error: string, status: number): Response => Response.json({ error }, { status });
const CANNOT = (what: string): string =>
  `Trash holds ${what} that cannot be deleted here. Nothing was deleted.`;
export const CHANGED = "The list changed since this question was opened. Nothing was deleted. Close it and look at Trash again.";

function chunks<T>(list: readonly T[], size: number): T[][] {
  const parts: T[][] = [];
  for (let at = 0; at < list.length; at += size) parts.push(list.slice(at, at + size));
  return parts;
}
function decoded(raw: unknown): T_TrashAsk | undefined {
  const ask = decodeTrashAsk(raw);
  return ask instanceof Refusal ? undefined : ask;
}

/** Which of these the service deleted for good. Without a clear answer: none. */
export async function gone(service: Service, sessions: readonly string[]): Promise<T_GoneItem[]> {
  const found: T_GoneItem[] = [];
  for (const part of chunks(sessions, 1000)) {
    const ask = decoded({ tag: "gone", sessions: part });
    const answer = ask === undefined ? undefined : await service.trash(ask);
    if (answer?.tag !== "ok") continue;
    found.push(...answer.state.gone.filter((item) => part.includes(item.session)));
  }
  return found;
}

type Kept = Pick<Storage, "getItem" | "setItem">;
interface Told {
  readonly version: number | undefined;
  /** The number of all that it held. */
  readonly content: number | undefined;
  readonly at: number;
  /** The session that took it along, as the page names it. */
  readonly root: string | undefined;
  /** Why it stays, for all that go together. */
  readonly kept: string | undefined;
}
interface Move {
  readonly session: string;
  readonly version: number | null;
  /** The changes of this session that the history had before this move. */
  readonly known: readonly string[];
  /** Only for forgetting it. */
  readonly at: number;
}
interface Entry {
  readonly id: string;
  readonly undoing: boolean;
  readonly sessions: readonly unknown[];
}
/** A session, whose Trash, and the service's word on how long it waited. */
type Row = Pick<
  T_Summary,
  "session" | "trash_root" | "login_scope" | "trashed_ms" | "trash_version" | "trash_content" | "trash_waited_ms" | "trash_kept" | "trash_kept_reason"
>;

const MOVES = "matrix.trashMoves.v1";
const HISTORY = ["matrix.undoHistory.v1", "cowboy.undoHistory.v1"];
/** The page keeps its history this long. */
const DAY_MS = 86_400_000;
const OFF = "Kept in Trash. Deleting permanently is switched off here.";
const DRIFT_MS = 300_000;
const UNSURE = "It is not certain which move to Trash this takes back. Restore it from Trash.";

function stored(store: Kept | undefined, key: string): readonly unknown[] {
  try {
    const list: unknown = JSON.parse(store?.getItem(key) ?? "[]");
    return array(list) ? list : [];
  } catch {
    return [];
  }
}
function moves(store: Kept | undefined): Move[] {
  return stored(store, MOVES).flatMap((it) => {
    if (!record(it)) return [];
    const { session, version, at, known } = it;
    if (typeof session !== "string" || typeof at !== "number" || !array(known)) return [];
    if (typeof version !== "number" && version !== null) return [];
    return [{ session, version, at, known: known.filter((id): id is string => typeof id === "string") }];
  });
}

/**
 * The page knows a move to the Trash by its ID and time only. This keeps which
 * move it was told of, and which one each change of its Undo history was.
 */
export class TrashView {
  readonly #versions = new Map<number, Row>();
  readonly #times = new WeakMap<Row, number>();
  readonly #rows = new Map<string, Row>();
  readonly #told = new Map<string, Told>();
  readonly #titles = new Map<string, string>();
  readonly #store: () => Kept | undefined;
  readonly #question: Question;
  /** Whether the service deletes at all. The page counts down otherwise too. */
  deletes = false;
  empty = false;
  folders: () => T_Folders | undefined = () => undefined;

  constructor(store: () => Kept | undefined, question: Question = asked) {
    this.#store = store;
    this.#question = question;
    question.watch({
      shelf: () => {
        const shelf = new Map<string, string>();
        for (const [session, { version, content, root, kept }] of this.#told)
          shelf.set(session, JSON.stringify([version ?? null, root ?? null, kept ?? null, content ?? null]));
        const snapshot = this.folders();
        for (const f of snapshot?.folders ?? [])
          if (f.trashed_ms !== undefined)
            shelf.set("folder:" + f.id, JSON.stringify([snapshot?.revision, f.trash_batch, f.trashed_ms, f.parent]));
        return shelf;
      },
      folder: (id) => this.folders()?.folders.find((f) => f.id === id)?.trashed_ms,
      undoing: () => this.#history().flatMap(({ id, undoing }) => (undoing ? [id] : [])),
    });
  }

  learn(rows: readonly Row[]): void {
    for (const row of rows) {
      const last = this.#rows.get(row.session)?.trash_version;
      if (last !== undefined) this.#versions.delete(last);
      this.#rows.set(row.session, row);
      if (row.trash_version !== undefined && row.trashed_ms !== undefined)
        this.#versions.set(row.trash_version, row);
    }
  }
  forget(session: string): void {
    const last = this.#rows.get(session)?.trash_version;
    if (last !== undefined) this.#versions.delete(last);
    this.#rows.delete(session);
    this.#told.delete(session);
    this.#titles.delete(session);
  }

  /** What the row of this session says of the Trash. */
  show(row: Row, title: string): Json {
    this.learn([row]);
    this.#titles.set(row.session, title);
    const now = this.#now(row);
    if (now === undefined) {
      this.#told.delete(row.session);
      return {};
    }
    this.#told.set(row.session, now);
    return {
      trashed_at_ms: now.at,
      ...(now.root === undefined ? {} : { trashed_with: now.root }),
      ...(now.kept === undefined ? {} : { trash_kept: true, trash_kept_reason: now.kept }),
    };
  }
  /** Rows that say something else now, because the session above them changed. */
  stale(): string[] {
    const kept = this.#kept();
    return [...this.#told].flatMap(([session, told]) => {
      const row = this.#rows.get(session);
      const now = row === undefined ? undefined : this.#now(row, kept);
      return now?.at === told.at && now.root === told.root && now.kept === told.kept ? [] : [session];
    });
  }

  // A parent link alone cannot prove that two sessions were moved together.
  #root(row: Row): Row {
    return row.trash_root === undefined ? row : (this.#versions.get(row.trash_root) ?? row);
  }
  /** What keeps one of them keeps all that go with it. */
  #kept(): ReadonlyMap<string, string> {
    const roots = new Map<string, string>();
    for (const row of this.#rows.values())
      if (row.trashed_ms !== undefined && row.trash_kept === true)
        roots.set(this.#root(row).session, `Kept in Trash: ${row.trash_kept_reason ?? "it needs a person"}.`);
    return roots;
  }
  #now(row: Row, kept = this.#kept()): Told | undefined {
    if (row.trashed_ms === undefined) return undefined;
    const root = this.#root(row);
    // The page counts only those of one owner as one.
    const along = root !== row && (root.login_scope === undefined) === (row.login_scope === undefined);
    return {
      version: row.trash_version,
      content: row.trash_content,
      at: this.#at(along ? root : row),
      root: along ? root.session : undefined,
      kept: this.deletes ? kept.get(root.session) : OFF,
    };
  }
  /** The page counts down from here. The service counts only what it saw itself. */
  #at(row: Row): number {
    // A child can be listed before the root. Sample the clock only once per
    // summary so the old page sees the exact same time for the whole group.
    const known = this.#times.get(row);
    if (known !== undefined) return known;
    const before = this.#told.get(row.session);
    const same = before !== undefined && before.version === row.trash_version && before.root === undefined;
    const at = row.trash_waited_ms === undefined ? (row.trashed_ms ?? 0) : Date.now() - row.trash_waited_ms;
    const stable = same && Math.abs(before.at - at) < DRIFT_MS;
    // Another move is another time for the page, also in the same moment.
    const time = stable ? before.at : before !== undefined && !same && before.at === at ? at + 1 : at;
    this.#times.set(row, time);
    return time;
  }

  /**
   * The moves that the person saw when the confirmation opened, also of those
   * that go along. Otherwise why nothing goes: something of it is different now,
   * or nobody knows.
   */
  plan(
    wanted: readonly { readonly id: string; readonly at: unknown }[],
    drafts: readonly { readonly id: unknown; readonly state: string }[] = [],
    folders?: T_FolderPlan,
    roots = 0,
  ): T_TrashItems | string {
    const yes = this.#question.confirmed();
    if (yes === undefined) return CHANGED;
    const { kind, seen, now } = yes;
    const trees = new Set<string>(folders?.items.map((f) => f.id));
    const filed = (shelf: Shelf): string[] =>
      [...shelf].flatMap(([key, folder]) => (key.startsWith("filed:") && trees.has(folder) ? [key.slice(6)] : []));
    if ([...trees].some((id) => !seen.has("folder:" + id))) return CHANGED;
    if (kind === "all" && trees.size > 0 && !this.empty) return CHANGED;
    if (kind === "item") {
      // One folder with all that is in it, or one other item.
      if (roots > 0) {
        const inside = new Set<string>(this.folders()?.places.flatMap((p) => (trees.has(p.folder ?? "") ? [p.session] : [])));
        if (roots !== 1 || wanted.some(({ id }) => !inside.has(id))) return CHANGED;
        if (drafts.length !== filed(seen).length) return CHANGED;
      } else if (wanted.length + drafts.length !== 1) return CHANGED;
    }
    if (drafts.some(({ id, state }) => typeof id !== "string" || seen.get("draft:" + id) !== state)) return CHANGED;
    const named = new Set(drafts.map(({ id }) => id));
    // Whatever is in a folder goes with it, so the page has to name it.
    if (named.size !== drafts.length || filed(seen).some((id) => !named.has(id))) return CHANGED;
    const plan = new Map<string, { version: number; content: number }>();
    for (const { id, at } of wanted) {
      const told = this.#told.get(id);
      if (told?.version === undefined || told.content === undefined || told.at !== at) return CHANGED;
      plan.set(id, { version: told.version, content: told.content });
    }
    for (const [session, { version, content, root }] of this.#told)
      if (root !== undefined && plan.has(root)) {
        if (version === undefined || content === undefined) return CHANGED;
        // Beside a folder the question counts only what is in it.
        if (trees.size > 0 && !plan.has(session)) return outside(nonEmpty(this.#titles.get(root)) ?? "Session");
        plan.set(session, { version, content });
      }
    // One item with all that belongs to it. For the whole Trash, all of it.
    const part = (shelf: Shelf): string =>
      JSON.stringify(
        [...shelf].filter(([key, state]) => {
          if (kind === "all" || plan.has(key)) return true;
          const [, about, id] = /^(folder|draft|filed):(.*)$/s.exec(key) ?? [];
          if (about === undefined) return wanted.some((it) => goes(state, it.id));
          return about === "folder" ? trees.has(id ?? "") : about === "draft" ? named.has(id) : trees.has(state);
        }).sort(([a],[b]) => a < b ? -1 : a > b ? 1 : 0),
      );
    if (part(seen) !== part(now)) return CHANGED;
    const items = decodeTrashItems([...plan].map(([session, seen]) => ({ session, ...seen })));
    return items instanceof Refusal ? CHANGED : items;
  }

  /** The changes of this session in the history now. Asked before a move, because
   *  the live list can show the move, and the page write it down, before its answer. */
  before(session: string): readonly string[] {
    return this.#history().flatMap(({ id, sessions }) => (sessions.includes(session) ? [id] : []));
  }
  /** This device moved it. Its Undo means this move and no later one. */
  moved(session: string, version: number | undefined, known: readonly string[] = this.before(session)): void {
    const list = moves(this.#store()).filter((it) => it.at > Date.now() - DAY_MS);
    list.push({ session, version: version ?? null, known, at: Date.now() });
    try {
      this.#store()?.setItem(MOVES, JSON.stringify(list.slice(-400)));
    } catch {
      /* Then its Undo is refused, and Trash still restores it. */
    }
  }
  #history(): Entry[] {
    const store = this.#store();
    const key = HISTORY.find((name) => store?.getItem(name) != null) ?? "";
    return stored(store, key).flatMap((entry) => {
      if (!record(entry)) return [];
      const { id, state, steps } = entry;
      if (typeof id !== "string") return [];
      const sessions = (array(steps) ? steps : []).flatMap((step) =>
        record(step) && step["kind"] === "restore_trash" && array(step["sessions"]) ? step["sessions"] : [],
      );
      return [{ id, undoing: state === "undoing", sessions }];
    });
  }
  /** The move that this change of the history was. The page writes a change down
   *  after its move and before the next one, so it is the only one that is new
   *  since the move. No clock has a say in it. In doubt it is none. */
  #meant(session: string, entry: string): number | undefined {
    const own = moves(this.#store()).filter((it) => it.session === session);
    const changes = this.#history().flatMap(({ id, sessions }) => (sessions.includes(session) ? [id] : []));
    // For each move the changes that came with it: not there before, but before the next.
    const came = own.map(({ known }, n) => (own[n + 1]?.known ?? changes).filter((id) => !known.includes(id)));
    const at = came.findIndex((ids) => ids.includes(entry));
    // A move before it without a change of its own may be the one that is meant.
    if (at < 0 || came.slice(0, at + 1).some((ids) => ids.length !== 1)) return undefined;
    return own[at]?.version ?? undefined;
  }
  /** Which move a Restore of the page means, or why it means none. The version
   *  shown now is never a guess for an Undo. */
  restores(session: string): Restoring | string {
    const undone = this.#history().filter((it) => it.undoing && it.sessions.includes(session) && this.#question.undone(it.id));
    const [undo] = undone;
    if (undo !== undefined) {
      const version = undone.length > 1 ? undefined : this.#meant(session, undo.id);
      return version === undefined ? UNSURE : { kind: "restore", version };
    }
    const title = this.#titles.get(session);
    return title !== undefined && this.#question.restored(nonEmpty(title) ?? "Session") ? { kind: "restore_shown" } : UNSURE;
  }
}
export type Restoring =
  | { readonly kind: "restore"; readonly version: number }
  | { readonly kind: "restore_shown" };
function goes(state: string, root: string): boolean {
  const told: unknown = JSON.parse(state);
  return array(told) && told[1] === root;
}

/** Tells of the drafts that go to the page. */
export function learnDrafts(raw: unknown, question: Question = asked): void {
  const all = record(raw) && array(raw["entries"]);
  const list = all && array(raw["entries"]) ? raw["entries"] : [raw];
  question.drafts(
    list.flatMap((it) => {
      if (!record(it) || typeof it["id"] !== "string" || it["revision"] === undefined) return [];
      const { id, revision, deleted, trashed_at_ms: at, parent_id: parent } = it;
      return [{ id, revision, deleted: deleted === true, at, parent: typeof parent === "string" ? parent : undefined }];
    }),
    all,
  );
}
/** Whether this deletes the one draft that the open question showed, as it still is. */
export function draftConfirmed(body: unknown, question: Question = asked): boolean {
  const yes = question.confirmed();
  const targets = record(body) && array(body["targets"]) ? body["targets"] : [];
  const [target] = targets;
  if (yes?.kind !== "item" || targets.length !== 1 || !record(target)) return false;
  const key = `draft:${String(target["id"])}`;
  const state = draftState(target["expected_revision"], target["expected_trashed_at_ms"]);
  return yes.seen.get(key) === state && yes.now.get(key) === state;
}

export interface Rows {
  readonly title: (session: string) => string;
  readonly removed: (items: readonly T_GoneItem[]) => void;
  readonly refreshFolders: (plan: T_FolderPlan) => Promise<void>;
  /** What stayed is shown again as it is now. */
  readonly again: (sessions: readonly string[]) => void;
  /** Whether the drafts are here at all. */
  readonly library: boolean;
  readonly view: TrashView;
}
const outside = (title: string): string =>
  `"${title}" has sub-sessions outside this folder. Delete "${title}" permanently on its own first. Nothing was deleted.`;
const UNCLEAR = "Not confirmed. Look at the Trash before you try again.";

/** Asks once. A lost answer is asked for by the receipt, and nothing goes twice. */
async function erase(service: Service, ask: T_TrashAsk, operation: string): Promise<Shelved> {
  const start = performance.now();
  let answer = await service.trash(ask);
  while (answer.tag === "unknown" && performance.now() - start < PATIENCE_MS) {
    const receipt = decoded({ tag: "erased", operation });
    if (receipt === undefined) break;
    answer = await service.trash(receipt);
    if (answer.tag === "unknown") await new Promise((next) => setTimeout(next, 500));
  }
  return answer;
}

/** The old page lists each root with its descendants. Bind every name to
 * the displayed batch, never to a fresh listing fetched after confirmation. */
function folderPlan(
  snapshot: T_Folders | undefined,
  roots: readonly unknown[],
  sessions: ReadonlySet<string>,
): T_FolderPlan | undefined {
  if (snapshot == null) return undefined;
  const items: T_TrashFolder[] = [];
  const used = new Set<string>();
  for (const root of roots) {
    if (!record(root) || typeof root["id"] !== "string") return undefined;
    const below = root["expected_subfolders"];
    const members = root["expected_sessions"];
    if (!array(below) || !array(members)) return undefined;
    const ids = new Set<string>([root["id"]]);
    for (const id of ids)
      for (const row of snapshot.folders) if (row.parent === id) ids.add(row.id);
    const same = (expected: readonly unknown[], actual: string[]): boolean =>
      expected.length === actual.length && new Set(expected).size === actual.length &&
      actual.every((id) => expected.includes(id));
    if (!same(below, [...ids].slice(1))) return undefined;
    const filed = snapshot.places.filter((p) => p.folder !== undefined && ids.has(p.folder)).map((p) => p.session);
    if (!same(members, filed) || filed.some((id) => !sessions.has(id))) return undefined;
    for (const id of ids) {
      const row = snapshot.folders.find((f) => f.id === id);
      if (used.has(id) || row?.trashed_ms === undefined || row.trash_batch === undefined) return undefined;
      if (id === root["id"] && row.trashed_ms !== root["expected_trashed_at_ms"]) return undefined;
      used.add(id);
      items.push({ id: row.id, batch: row.trash_batch, trashed_ms: row.trashed_ms });
    }
  }
  return { revision: snapshot.revision, items };
}

/** `POST /api/trash/purge-plan`. All of it goes, or nothing and the page hears why. */
export async function purge(service: Service, body: unknown, rows: Rows): Promise<Response> {
  if (!record(body) || !array(body["sessions"])) return no("Invalid Trash change.", 400);
  const [folders, wishes] = [body["folders"] ?? [], body["drafts"] ?? []];
  if (!array(folders) || !array(wishes)) return no(CANNOT("folders"), 409);
  if (wishes.length > 0 && !rows.library) return no(CANNOT("drafts"), 409);
  const wanted: { id: string; at: unknown }[] = [];
  for (const item of body["sessions"]) {
    if (!record(item) || typeof item["id"] !== "string") return no(CHANGED, 409);
    wanted.push({ id: item["id"], at: item["expected_trashed_at_ms"] });
  }
  const tree = folders.length > 0 ? folderPlan(rows.view.folders(), folders, new Set(wanted.map((s) => s.id))) : undefined;
  const sessions = rows.view.plan(
    wanted,
    wishes.map((it) =>
      record(it)
        ? { id: it["id"], state: draftState(it["expected_revision"], it["expected_trashed_at_ms"]) }
        : { id: undefined, state: "" },
    ),
    tree,
    folders.length,
  );
  if (typeof sessions === "string") return no(sessions, 409);
  if (folders.length > 0 && tree == null) return no(CHANGED, 409);
  const drafts = wishes.map((it) =>
    record(it) ? { id: it["id"], revision: it["expected_revision"], trashed_ms: it["expected_trashed_at_ms"] } : it,
  );
  if (sessions.length > AT_ONCE || drafts.length > AT_ONCE / 2)
    return no("Too much for one step. Delete some items of the Trash on their own first. Nothing was deleted.", 409);
  if (sessions.length + drafts.length + folders.length === 0) return Response.json({ purged_drafts: [] });
  const operation = "t-" + crypto.randomUUID();
  const ask = decoded({ tag: "erase", operation, sessions, ...(tree != null ? { folders: tree } : {}), ...(drafts.length > 0 ? { drafts } : {}) });
  if (ask === undefined) return no(CHANGED, 409);

  const answer = await erase(service, ask, operation);
  if (answer.tag === "unknown") return no(UNCLEAR, 503);
  if (answer.tag === "refused") return no(answer.reason.replace(/^not accepted: /, ""), 409);
  const { done, gone, kept } = answer.state;
  if (done === true) {
    rows.removed(gone);
    if (tree != null) await rows.refreshFolders(tree).catch(() => undefined);
    return Response.json({
      purged_drafts: (answer.state.drafts ?? []).map((it) => ({ ...it, purged: true })),
    });
  }
  rows.again(sessions.map((it) => it.session));
  const names = kept.slice(0, 3).map(({ session, reason }) => `"${rows.title(session)}": ${reason}`);
  const more = kept.length > 3 ? ` ${String(kept.length - 3)} more stay in Trash.` : "";
  return no(`Nothing was deleted.${names.length > 0 ? ` ${names.join("; ")}.` : " Try again."}${more}`, 409);
}

const preferences = ({ retention }: T_TrashState, dataset: unknown): Response | undefined =>
  retention === undefined
    ? undefined
    : Response.json({
        preferences: {
          revision: retention.revision,
          values: { retention_days: retention.days },
        },
        dataset: { dataset_id: dataset },
      });

/** `GET /api/preferences/trash`, or undefined without a waiting time. */
export async function waits(service: Service, dataset: unknown): Promise<Response | undefined> {
  const answer = await service.trash();
  return answer.tag === "ok"
    ? preferences(answer.state, dataset)
    : no("Trash settings are unavailable.", 503);
}

/** `PUT /api/preferences` of the Trash. The service keeps the operation with the choice. */
export async function keepFor(
  service: Service,
  body: Json,
  dataset: unknown,
): Promise<Response | undefined> {
  const changes = body["changes"];
  const ask = decoded({
    tag: "keep_for",
    operation: body["operation"],
    revision: body["expected_revision"],
    days: record(changes) ? changes["retention_days"] : undefined,
  });
  if (ask === undefined) return no("Choose 1 to 365 days.", 400);
  let answer = await service.trash(ask);
  if (answer.tag === "unknown") answer = await service.trash(ask);
  if (answer.tag === "ok") return preferences(answer.state, dataset);
  return answer.tag === "refused"
    ? no(answer.reason, 409)
    : no("Not confirmed. Look at the setting before you try again.", 503);
}
