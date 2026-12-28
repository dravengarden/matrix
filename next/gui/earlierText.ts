// Earlier releases kept the text typed for a session under a name of their own.
// The page of today does not look there. Such a text goes to the editor only
// where nothing was written since. Any other one stays stored and is shown
// beside the page until a person deletes it.
import { array, record } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

const EARLIER = "matrix:joined-draft:";
const TODAY = "matrix:composer-draft:";
const FORMER = "cowboy:composer-draft:";
type Store = Pick<Storage, "getItem" | "setItem" | "removeItem" | "length" | "key">;

export interface Text {
  readonly session: string;
  readonly text: string;
  readonly attachments: number;
  /** The editor's place holds another text. */
  readonly newer: boolean;
  /** Goes to the editor at the next start, if nothing is there. */
  readonly next: boolean;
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
function hold(storage: Store, key: string, held = true): void {
  const row = parsed(storage.getItem(key));
  if (row === undefined) return;
  const { text, ...rest } = row;
  try {
    storage.setItem(key, JSON.stringify(held ? { ...rest, text } : { text, ...rest }));
  } catch {
    // It stays as it is, and is shown all the same.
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

export function earlierTexts(storage: Store): Text[] {
  return keysOf(storage).flatMap((key) => {
    const raw = storage.getItem(key);
    const row = parsed(raw);
    if (raw === null || row === undefined || empty(row)) return [];
    const session = key.slice(EARLIER.length);
    return [{
      session,
      text: String(row["text"]),
      attachments: array(row["attachments"]) ? row["attachments"].length : 0,
      newer: present(storage, session) !== null,
      next: !isHeld(raw),
    }];
  });
}

const css = (el: HTMLElement, style: Partial<CSSStyleDeclaration>): void => void Object.assign(el.style, style);
function element(tag: string, text: string, style: Partial<CSSStyleDeclaration> = {}): HTMLElement {
  const el = document.createElement(tag);
  el.textContent = text;
  css(el, style);
  return el;
}

export class EarlierText {
  /** Sessions this person has, with their titles. No other text is shown. */
  readonly #titles = new Map<string, string>();
  /** Texts kept only by this tab, because no storage was left for them. */
  readonly #unsaved = new Map<string, string>();
  readonly #others = new Map<string, string>();
  #moved = new Map<string, string>();
  #card: HTMLElement | undefined;
  #shown = "";
  #closed = false;

  start(): void {
    try {
      this.#moved = carryDrafts(localStorage);
    } catch {
      return; // No storage at all.
    }
    globalThis.addEventListener("storage", (event) => {
      const session = event.key?.startsWith(TODAY) ? event.key.slice(TODAY.length) : undefined;
      const raw = session === undefined ? undefined : this.#moved.get(session);
      try {
        follow(localStorage, this.#others, event);
        if (overwritten(localStorage, this.#moved, event)) this.#closed = false;
        else if (!event.key?.startsWith(EARLIER)) return;
      } catch {
        if (session !== undefined && raw !== undefined) this.#unsaved.set(session, raw);
        this.#closed = false;
      }
      this.#show();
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
    this.#closed = false;
    this.#show();
  }

  take({ type, sessions, session }: Json): void {
    const rows = type === "sessions" && array(sessions) ? sessions : type === "session_updated" ? [session] : [];
    if (rows.length === 0) return;
    for (const row of rows)
      if (record(row) && typeof row["id"] === "string")
        this.#titles.set(row["id"], typeof row["title"] === "string" ? row["title"] : "");
    this.#show();
  }

  signedOut(): void {
    this.#titles.clear();
    this.#unsaved.clear();
    this.#show();
  }

  #texts(): (Text & { readonly unsaved?: true })[] {
    let stored: Text[] = [];
    try {
      stored = earlierTexts(localStorage);
    } catch {
      // Without a storage nothing was kept there.
    }
    const own = [...this.#unsaved].map(([session, raw]) => ({
      session, text: String(parsed(raw)?.["text"]), attachments: 0, newer: true, next: false, unsaved: true as const,
    }));
    return [...own, ...stored].filter(({ session }) => this.#titles.has(session));
  }

  #show(): void {
    const texts = this.#closed ? [] : this.#texts();
    const shown = JSON.stringify(texts.map((row) => [row, this.#titles.get(row.session)]));
    if (shown === this.#shown) return;
    this.#shown = shown;
    this.#card?.remove();
    this.#card = undefined;
    if (texts.length === 0) return;
    const card = element("section", "", {
      position: "fixed", zIndex: "2147483000", left: "12px", right: "12px", margin: "0 auto", maxWidth: "480px",
      top: "calc(env(safe-area-inset-top, 0px) + 60px)", maxHeight: "50vh", overflow: "auto", padding: "12px",
      borderRadius: "12px", border: "1px solid #8886", background: "Canvas", color: "CanvasText",
      colorScheme: "light dark", font: "14px/1.4 system-ui, sans-serif", boxShadow: "0 4px 24px #0004",
    });
    card.dataset["earlierText"] = "";
    card.setAttribute("aria-label", "Earlier unsent text");
    card.append(element("strong", "Earlier unsent text"));
    for (const row of texts) card.append(this.#row(row));
    card.append(this.#button("Later", () => {
      this.#closed = true;
      this.#show();
    }));
    this.#card = card;
    document.body.append(card);
  }

  #row(row: Text & { readonly unsaved?: true }): HTMLElement {
    const { session, text, attachments, newer, next, unsaved } = row;
    const box = element("div", "", { margin: "8px 0 12px" });
    const title = this.#titles.get(session);
    if (title) box.append(element("div", title, { opacity: "0.7" }));
    const words = element("pre", text, {
      margin: "6px 0", maxHeight: "20vh", overflow: "auto", whiteSpace: "pre-wrap", overflowWrap: "anywhere",
      font: "inherit", userSelect: "text", webkitUserSelect: "text",
    });
    const state = unsaved
      ? "This device’s storage is full. Copy this text now, it is not saved."
      : next
        ? "Goes into the editor when Matrix opens again, if the editor is empty."
        : newer
          ? "The editor has a newer text. This one is still saved on this device."
          : "This text is still saved on this device. It was not put into the editor, because the storage was full or a newer text was there.";
    const more = attachments === 0 ? "" : ` It has ${attachments} attachment${attachments === 1 ? "" : "s"}.`;
    box.append(words, element("div", state + more, { opacity: "0.7" }));
    const copy = this.#button("Copy", () => {
      const done = (): void => void (copy.textContent = "Copied");
      const select = (): void => {
        getSelection()?.selectAllChildren(words);
        copy.textContent = "Selected, copy it by hand";
      };
      if (navigator.clipboard === undefined) select();
      else navigator.clipboard.writeText(text).then(done, select);
    });
    box.append(copy);
    if (!newer && !next)
      box.append(this.#button("Put in editor next time", () => {
        hold(localStorage, EARLIER + session, false);
        this.#show();
      }));
    box.append(this.#button("Delete", () => {
      if (unsaved) this.#unsaved.delete(session);
      else localStorage.removeItem(EARLIER + session);
      this.#show();
    }));
    return box;
  }

  #button(name: string, press: () => void): HTMLElement {
    const button = element("button", name, {
      font: "inherit", minHeight: "40px", margin: "6px 8px 0 0", padding: "0 12px", borderRadius: "8px",
      border: "1px solid #8886", background: "transparent", color: "inherit", cursor: "pointer",
    });
    button.setAttribute("type", "button");
    button.addEventListener("click", press);
    return button;
  }
}
