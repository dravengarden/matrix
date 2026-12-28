// Earlier releases kept the text typed for a session under a name of their own.
// The page of today does not look there. Such a text goes to the editor only
// where nothing was written since. Any other one stays stored here until the
// service has it as a draft of that session.
import { array, record } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

const EARLIER = "matrix:joined-draft:";
const TODAY = "matrix:composer-draft:";
const FORMER = "cowboy:composer-draft:";
type Store = Pick<Storage, "getItem" | "setItem" | "removeItem" | "length" | "key">;

export interface Text {
  readonly session: string;
  readonly raw: string;
  readonly text: string;
  readonly content: readonly unknown[];
}
function parsed(raw: string | null): Json | undefined {
  try {
    const row: unknown = JSON.parse(raw ?? "null");
    return record(row) && typeof row["text"] === "string" ? row : undefined;
  } catch {
    return undefined;
  }
}
const empty = (row: Json): boolean =>
  row["text"] === "" && row["attachmentsInDatabase"] !== true &&
  !(array(row["attachments"]) && row["attachments"].length > 0);

// A text that did not go to the editor at once never goes there by itself
// later: by then the place may have been used and emptied. The order of the
// members says so, because the same length can be stored on a full device too.
const isHeld = (raw: string): boolean => !raw.startsWith('{"text":');
function hold(storage: Store, key: string): void {
  const row = parsed(storage.getItem(key));
  if (row === undefined) return;
  const { text, ...rest } = row;
  try {
    storage.setItem(key, JSON.stringify({ ...rest, text }));
  } catch {
    // It stays as it is, and becomes a draft all the same.
  }
}
const keysOf = (storage: Store): string[] =>
  Array.from({ length: storage.length }, (_, i) => storage.key(i))
    .filter((key) => key !== null)
    .filter((key) => key.startsWith(EARLIER));
const present = (storage: Store, session: string): string | null =>
  storage.getItem(TODAY + session) ?? storage.getItem(FORMER + session);

/** Runs before the page reads its texts. Returns what it moved, by session. */
export function carryDrafts(storage: Store): Map<string, string> {
  const moved = new Map<string, string>();
  for (const key of keysOf(storage)) {
    const session = key.slice(EARLIER.length);
    const raw = storage.getItem(key);
    const row = parsed(raw);
    if (raw === null || row === undefined) continue;
    const there = present(storage, session);
    if (empty(row) || there === raw) {
      storage.removeItem(key);
      continue;
    }
    if (isHeld(raw)) continue;
    if (there === null) {
      try {
        storage.setItem(TODAY + session, raw);
        storage.removeItem(key);
        moved.set(session, raw);
        continue;
      } catch {
        // A full device keeps the text where it is.
      }
    }
    hold(storage, key);
  }
  return moved;
}

/** Another tab wrote where a text was moved to. Its text stays, and the moved
 *  one returns to its own place, unless this tab replaced it before. */
export function overwritten(
  storage: Store,
  moved: Map<string, string>,
  event: Pick<StorageEvent, "key" | "oldValue" | "newValue">,
): boolean {
  if (!event.key?.startsWith(TODAY)) return false;
  const session = event.key.slice(TODAY.length);
  const raw = moved.get(session);
  if (raw === undefined || event.newValue === raw) return false;
  moved.delete(session);
  if (event.oldValue !== raw && event.oldValue !== null) return false;
  // Both tabs wrote at the same moment, and the older text came last.
  if (event.newValue !== null && storage.getItem(event.key) === raw)
    storage.setItem(event.key, event.newValue);
  if (storage.getItem(EARLIER + session) === null) storage.setItem(EARLIER + session, raw);
  hold(storage, EARLIER + session);
  return true;
}

/** Another tab moved a text while this page was open. This page has not read it
 *  and may write over it. Follows that text, then finds out and brings it back. */
export function follow(
  storage: Store,
  others: Map<string, string>,
  { key, oldValue, newValue }: Pick<StorageEvent, "key" | "oldValue" | "newValue">,
): void {
  if (key?.startsWith(TODAY)) others.delete(key.slice(TODAY.length));
  if (!key?.startsWith(EARLIER) || newValue !== null || oldValue === null) return;
  const session = key.slice(EARLIER.length);
  if (storage.getItem(TODAY + session) === oldValue) others.set(session, oldValue);
}
export function replaced(storage: Store, others: Map<string, string>): boolean {
  let found = false;
  for (const [session, raw] of others) {
    if (storage.getItem(TODAY + session) === raw) continue;
    if (storage.getItem(EARLIER + session) === null) storage.setItem(EARLIER + session, raw);
    hold(storage, EARLIER + session);
    others.delete(session);
    found = true;
  }
  return found;
}

const PICTURE = /!\[[^\]]*\]\((?:matrix-att:|cowboy-att:)[^)]+\)/g;
function textOf(session: string, raw: string | null): Text[] {
  const row = parsed(raw);
  if (raw === null || row === undefined || empty(row)) return [];
  const files = array(row["attachments"]) ? row["attachments"] : [];
  const content = files.flatMap((file) => (record(file) && record(file["block"]) ? [file["block"]] : []));
  // Pictures kept in the database return to the editor of the page by themselves.
  const text = String(row["text"]);
  return [{ session, raw, text: content.length > 0 ? text : text.replace(PICTURE, ""), content }];
}
export const earlierTexts = (storage: Store): Text[] =>
  keysOf(storage).flatMap((key) => textOf(key.slice(EARLIER.length), storage.getItem(key)));

/** The same text always asks for the same draft, from every tab and start. */
export async function operationOf({ session, raw }: Text): Promise<string> {
  const { text, ...rest } = parsed(raw) ?? {};
  const bytes = new TextEncoder().encode(JSON.stringify([session, rest, text]));
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return "c-earlier-" + Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
}

interface Page {
  /** Undefined without a connection. True only once the service has the draft. */
  keep(text: Text, operation: string): Promise<boolean> | undefined;
  tell(message: string): void;
}

const RETRY_MS = 5000;

export class EarlierText {
  /** Sessions this person has, with their titles. No other text is touched. */
  readonly #titles = new Map<string, string>();
  /** Texts kept only by this tab, because no storage was left for them. */
  readonly #unsaved = new Map<string, string>();
  readonly #others = new Map<string, string>();
  readonly #told = new Set<string>();
  readonly #page: Page;
  #moved = new Map<string, string>();
  #running = false;
  readonly #started = Date.now();
  constructor(page: Page) {
    this.#page = page;
  }

  start(): void {
    try {
      this.#moved = carryDrafts(localStorage);
    } catch {
      return; // No storage at all.
    }
    globalThis.addEventListener("storage", (event) => {
      if (!(event instanceof StorageEvent)) return;
      const session = event.key?.startsWith(TODAY) ? event.key.slice(TODAY.length) : undefined;
      const raw = session === undefined ? undefined : this.#moved.get(session);
      try {
        follow(localStorage, this.#others, event);
        if (!overwritten(localStorage, this.#moved, event)) return;
      } catch {
        if (session !== undefined && raw !== undefined) this.#unsaved.set(session, raw);
      }
      this.#save();
    });
    for (const type of ["visibilitychange", "pagehide", "focusout"])
      globalThis.addEventListener(type, () => this.#check());
    setInterval(() => this.#check(), 2000);
  }

  #check(): void {
    if (this.#others.size === 0) return;
    try {
      if (!replaced(localStorage, this.#others)) return;
    } catch {
      for (const [session, raw] of this.#others) this.#unsaved.set(session, raw);
      this.#others.clear();
    }
    this.#save();
  }

  take({ type, sessions }: Json): void {
    if (type !== "sessions" || !array(sessions)) return;
    for (const row of sessions)
      if (record(row) && typeof row["id"] === "string")
        this.#titles.set(row["id"], typeof row["title"] === "string" ? row["title"] : "");
    this.#save();
  }

  signedOut(): void {
    this.#titles.clear();
    this.#unsaved.clear();
  }

  #save(): void {
    if (this.#running) return;
    this.#running = true;
    this.#saveAll()
      .catch(() => true)
      .then((left) => {
        this.#running = false;
        if (left) setTimeout(() => this.#save(), RETRY_MS);
      })
      .catch(() => undefined);
  }

  /** Whether a text of this person is still without a draft. */
  async #saveAll(): Promise<boolean> {
    let left = false;
    const own = [...this.#unsaved].flatMap(([session, raw]) => textOf(session, raw));
    for (const row of [...own, ...earlierTexts(localStorage)]) {
      const title = this.#titles.get(row.session);
      if (title === undefined) continue;
      const operation = await operationOf(row);
      const stored = await this.#page.keep(row, operation)?.catch(() => false);
      if (stored !== true) left = true;
      // The connection of a page that just opened is on its way.
      if (stored === undefined && Date.now() - this.#started < 2 * RETRY_MS) continue;
      const where = title === "" ? "" : " in “" + title + "”";
      if (stored === true) {
        if (own.includes(row)) this.#unsaved.delete(row.session);
        // Only the text that was saved. An older tab may have written since.
        else if (localStorage.getItem(EARLIER + row.session) === row.raw)
          localStorage.removeItem(EARLIER + row.session);
        this.#page.tell("Earlier unsent text saved as a draft" + where + ".");
      } else if (!this.#told.has(operation)) {
        this.#told.add(operation);
        const full = present(localStorage, row.session) === null || own.includes(row);
        this.#page.tell(
          (full ? "Storage on this device was full. " : "") +
            (own.includes(row)
              ? "Keep this page open: earlier unsent text" + where + " is not saved yet."
              : "Earlier unsent text" + where + " stays on this device until it can be saved as a draft."),
        );
      }
    }
    return left;
  }
}
