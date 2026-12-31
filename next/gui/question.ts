import { nonEmpty } from "./truth.ts";
// What the person saw and asked for on the unchanged page. The page says neither
// when a confirmation opened nor whether a Restore is an Undo, so both are told
// by the buttons that were used. Without them nothing is deleted or restored.

/** Each item of the Trash as the page was told of it, with its state. */
export type Shelf = ReadonlyMap<string, string>;
/** One item, or all of the Trash. */
export type Kind = "item" | "all";
export interface Confirmed {
  readonly kind: Kind;
  /** The Trash when the confirmation opened, and as it is now. */
  readonly seen: Shelf;
  readonly now: Shelf;
}
interface Watched {
  readonly shelf: () => Shelf;
  /** When this folder went to Trash. The page counts what is filed in it as there. */
  readonly folder?: (id: string) => number | undefined;
  /** The changes that the page takes back at the moment. */
  readonly undoing: () => readonly string[];
}
export interface Draft {
  readonly id: string;
  readonly revision: unknown;
  readonly deleted: boolean;
  readonly at: unknown;
  readonly parent: string | undefined;
}
export const draftState = (revision: unknown, at: unknown): string => JSON.stringify([revision ?? null, null, at ?? null]);
/** What the page asks for follows its button at once. No change of the clock counts. */
const FRESH_MS = 10_000;
const NEVER = Number.NEGATIVE_INFINITY;

export class Question {
  readonly #drafts = new Map<string, Draft>();
  #watched: Watched = { shelf: () => new Map(), undoing: () => [] };
  #open: { readonly kind: Kind; readonly seen: Shelf } | undefined;
  #confirmed = NEVER;
  #before: ReadonlySet<string> | undefined;
  #restore: { readonly at: number; readonly around: string } | undefined;

  watch(watched: Watched): void {
    this.#watched = watched;
  }
  /** Drafts as the page was given them. */
  drafts(list: readonly Draft[], all: boolean): void {
    if (all) this.#drafts.clear();
    for (const draft of list) this.#drafts.set(draft.id, draft);
  }
  #now(): Shelf {
    const now = new Map(this.#watched.shelf());
    for (const [id, { revision, deleted, at, parent }] of this.#drafts) {
      const folder = parent === undefined ? undefined : this.#watched.folder?.(parent);
      // The page deletes a draft that is only filed there by the time of its folder.
      if (deleted || folder !== undefined) now.set("draft:" + id, draftState(revision, deleted ? at : folder));
      if (folder !== undefined && parent !== undefined) now.set("filed:" + id, parent);
    }
    return now;
  }

  // Each of these comes before the page itself hears of the button.
  /** The confirmation shows what is there now. Later news change no answer. */
  opens(kind: Kind): void {
    this.#open = { kind, seen: this.#now() };
    this.#confirmed = NEVER;
  }
  confirms(): void {
    this.#confirmed = performance.now();
  }
  undoes(): void {
    this.#before = new Set(this.#watched.undoing());
    this.#restore = undefined;
  }
  restores(around: string): void {
    this.#restore = { at: performance.now(), around };
  }

  /** What the person said yes to, once for each time. */
  confirmed(): Confirmed | undefined {
    const fresh = performance.now() - this.#confirmed <= FRESH_MS;
    this.#confirmed = NEVER;
    return fresh && this.#open !== undefined ? { ...this.#open, now: this.#now() } : undefined;
  }
  /** Whether this change is one that the last Undo button started. */
  undone(entry: string): boolean {
    return this.#before?.has(entry) === false;
  }
  /** Once for each time the button was used, and only for the item beside it. */
  restored(title: string): boolean {
    const found = this.#restore;
    if (found === undefined || performance.now() - found.at > FRESH_MS || !found.around.includes(title)) return false;
    this.#restore = undefined;
    return true;
  }
}
export const question: Question = new Question();

const words = (element: Element | null | undefined): string => (element?.textContent ?? "").trim();
const DIALOG = '[role="dialog"]';

/** An ellipsis means that the button only opens the confirmation. */
function used(button: Element, asked: Question): void {
  const name = nonEmpty(words(button)) ?? (button.getAttribute("aria-label") ?? "");
  if (name.startsWith("Delete permanently…")) asked.opens("item");
  else if (name.startsWith("Empty Trash…")) asked.opens("all");
  else if (name.startsWith("Delete permanently")) asked.confirms();
  else if (/^Undo(?! history)/.test(name)) asked.undoes();
  else if (name.startsWith("Restore"))
    asked.restores(words(button.closest(DIALOG) ?? button.parentElement?.parentElement));
}
if (typeof document !== "undefined") {
  const first = { capture: true };
  globalThis.addEventListener(
    "click",
    ({ target }) => {
      const button = target instanceof Element ? target.closest("button") : null;
      if (button !== null) used(button, question);
    },
    first,
  );
  // The page takes this key for the main button of an open dialog.
  globalThis.addEventListener(
    "keydown",
    (event) => {
      if (!(event instanceof KeyboardEvent)) return;
      const { key, metaKey, ctrlKey, target } = event;
      if (key !== "Enter" || !(metaKey || ctrlKey)) return;
      if (!(target instanceof Element)) return;
      const dialog = target.closest(DIALOG);
      // The button that opened the confirmation is gone, so the key can come from
      // outside of it. The page takes it all the same. In doubt it is no yes.
      const near = dialog?.querySelectorAll("button") ?? target.closest("body")?.querySelectorAll(DIALOG + " button");
      const found = [...(near ?? [])].filter((it) =>
        /^(Delete permanently(?!…)|Restore(?! (and open|as draft)))/.test(words(it)),
      );
      const [main] = found;
      if (main !== undefined && (dialog !== null || found.length === 1)) used(main, question);
    },
    first,
  );
}
