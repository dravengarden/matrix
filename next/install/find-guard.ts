// The jump field of the desktop page searches what is loaded and says "No
// matching messages" also when an older one has the words. This adds what the
// service finds in the whole conversation, and brings the page to it.

export interface Hit {
  /** The first frame of the message. The page names the message by it. */
  readonly position: number;
  readonly person: boolean;
  /** Another session or Matrix itself wrote it, not the person. */
  readonly by?: "session" | "notice";
  readonly text: string;
}
export interface Hits {
  readonly found: readonly Hit[];
  /** Set when the older part has not been searched yet. */
  readonly before?: number;
}
export interface Finder {
  search(session: string, text: string, before: number | undefined, signal: AbortSignal): Promise<Hits>;
  /** The page's next question for older messages is answered back to this one.
   *  Ends once that answer is there. */
  reach(session: string, position: number, signal: AbortSignal): Promise<void>;
}

const POPOVER = "[data-message-jump-popover]";
const SCROLLER = "[data-desktop-transcript-scroller][data-transcript-session]";
const PAUSE_MS = 350;

/** What the person typed, or nothing if the page answers it alone. */
export function wanted(input: string): string | undefined {
  const text = input.trim().replace(/\s+/g, " ");
  return text.length < 2 || text.length > 200 || /^#?\d+$/.test(text) ? undefined : text;
}

/** All parts until something is found or everything has been searched. */
export async function searchAll(
  finder: Finder, session: string, text: string, from: number | undefined, signal: AbortSignal,
): Promise<Hits> {
  let before = from;
  for (;;) {
    const part = await finder.search(session, text, before, signal);
    signal.throwIfAborted();
    if (part.found.length > 0 || part.before === undefined) return part;
    if (before !== undefined && part.before >= before) throw new Error("The search does not advance.");
    before = part.before;
  }
}

function scrollerOf(popover: Element): HTMLElement | undefined {
  for (let at = popover.parentElement; at != null; at = at.parentElement) {
    const found = at.querySelector<HTMLElement>(SCROLLER);
    if (found != null) return found;
  }
  return undefined;
}

interface TranscriptScroller extends EventTarget {readonly dataset:DOMStringMap;querySelector(selector:string):object|null}
function go(scroller: TranscriptScroller, action: string, request?: object): void {
  scroller.dispatchEvent(new CustomEvent("cowboy:desktop-transcript-nav", {
    detail: { action, ...(request === undefined ? {} : { request }) },
  }));
}
const wait = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

export async function bring(finder: Finder, scroller: TranscriptScroller, hit: Hit, signal: AbortSignal): Promise<void> {
  const session = scroller.dataset["transcriptSession"] ?? "";
  const key = String(hit.position);
  const jump = async (): Promise<boolean> => {
    const settled = new Promise<void>((resolve) => go(scroller, "jump-message", { key, onSettled: resolve }));
    await Promise.race([settled, wait(4000)]);
    return scroller.querySelector(`[data-key="${CSS.escape(key)}"]`) !== null;
  };
  // The page may have it already, also from an earlier visit.
  if (await jump()) return;
  const enough = new AbortController();
  let there = false;
  const read = finder.reach(session, hit.position, AbortSignal.any([signal, enough.signal]))
    .then(() => { there = true; });
  read.catch(() => undefined);
  try {
    // The page asks once its upper end is seen, gives up after some seconds and
    // asks the same again. It then lays the messages out before it can go to one.
    for (let tries = 0, n = 1; tries < 25; tries += Number(there), n++) {
      signal.throwIfAborted();
      if (there && await jump()) return;
      go(scroller, "oldest");
      // It drops a question that comes while the one before is being laid out,
      // and asks no more until a new gesture. Not each time: a gesture holds
      // the layout back.
      if (!there && n % 8 === 0) for (const type of ["touchstart", "touchend"]) scroller.dispatchEvent(new Event(type));
      await Promise.race([wait(250), ...(there ? [] : [read])]);
    }
  } finally {
    enough.abort();
  }
  throw new Error("This message is not shown in this view.");
}

class Panel {
  readonly #root = document.createElement("div");
  readonly #status = document.createElement("div");
  readonly #list = document.createElement("div");
  readonly #finder: () => Finder | undefined;
  readonly #popover: HTMLElement;
  #end = new AbortController();

  constructor(popover: HTMLElement, finder: () => Finder | undefined) {
    this.#popover = popover;
    this.#finder = finder;
    this.#root.dataset["wholeConversation"] = "";
    this.#root.setAttribute("role", "group");
    this.#root.setAttribute("aria-label", "Whole conversation");
    this.#root.style.cssText = "flex:0 1 auto;min-height:0;display:flex;flex-direction:column;gap:2px;font-size:12px";
    this.#status.setAttribute("role", "status");
    this.#status.style.cssText = "padding:2px 6px;opacity:.75";
    this.#list.style.cssText = "overflow-y:auto;min-height:0;max-height:168px;overscroll-behavior:contain";
    this.#root.append(this.#status, this.#list);
    // The field's own keys must not take Enter away from these buttons.
    this.#root.addEventListener("keydown", (event) => {
      if (event.key !== "Escape") event.stopPropagation();
    });
  }

  ask(input: string): void {
    this.#end.abort();
    this.#end = new AbortController();
    const signal = this.#end.signal;
    const text = wanted(input);
    if (text === undefined) return this.#root.remove();
    this.#list.replaceChildren();
    this.#status.textContent = "Searching the whole conversation…";
    if (!this.#root.isConnected) this.#popover.lastElementChild?.before(this.#root);
    void wait(PAUSE_MS).then(() => this.#search(text, undefined, signal)).catch(error=>globalThis.reportError(error));
  }
  end(): void {
    this.#end.abort();
  }

  async #search(text: string, before: number | undefined, signal: AbortSignal): Promise<void> {
    if (signal.aborted) return;
    const finder = this.#finder();
    const session = scrollerOf(this.#popover)?.dataset["transcriptSession"];
    try {
      if (finder == null || session?.startsWith("n-") !== true) throw new Error("offline");
      const { found, before: rest } = await searchAll(finder, session, text, before, signal);
      if (signal.aborted) return;
      for (const hit of found) this.#list.append(this.#row(hit, signal));
      const count = this.#list.childElementCount;
      this.#status.textContent = count === 0 ? "Not found in the whole conversation."
        : rest === undefined ? `Whole conversation: ${String(count)} found`
        : `Newest ${String(count)} found. Older messages are not searched yet.`;
      if (rest !== undefined) {
        const more = this.#button("Search further back");
        more.addEventListener("click", () => {
          more.remove();
          this.#status.textContent = "Searching further back…";
          void this.#search(text, rest, signal).catch(error=>globalThis.reportError(error));
        });
        this.#list.append(more);
      }
    } catch {
      if (signal.aborted) return;
      // Nothing here may read like "not found".
      this.#status.textContent = "The older messages could not be searched. ";
      const again = this.#button("Try again");
      again.addEventListener("click", () => {
        again.remove();
        this.#status.textContent = "Searching the whole conversation…";
        void this.#search(text, before, signal).catch(error=>globalThis.reportError(error));
      });
      this.#list.append(again);
    }
  }

  #button(text: string): HTMLButtonElement {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = text;
    button.style.cssText = "display:block;width:100%;padding:5px 6px;border:0;border-radius:4px;background:none;color:inherit;font:inherit;text-align:left;cursor:pointer;overflow:hidden;text-overflow:ellipsis;white-space:nowrap";
    for (const [type, color] of [["pointerenter", "rgba(128,128,128,.18)"], ["focus", "rgba(128,128,128,.18)"], ["pointerleave", "none"], ["blur", "none"]] as const)
      button.addEventListener(type, () => { button.style.background = color; });
    return button;
  }

  #row(hit: Hit, signal: AbortSignal): HTMLButtonElement {
    const row = this.#button((hit.by === "session" ? "Session: " : hit.by === "notice" ? "Matrix: " : hit.person ? "You: " : "Agent: ") + hit.text);
    row.dataset["foundMessage"] = String(hit.position);
    row.title = hit.text;
    row.addEventListener("click", () => {
      const finder = this.#finder();
      const scroller = scrollerOf(this.#popover);
      if (finder == null || scroller == null) return;
      this.#status.textContent = "Loading the conversation up to this message…";
      bring(finder, scroller, hit, signal).then(
        // The page closes the field when something else is pressed.
        () => scroller.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })),
        (error: unknown) => {
          if (!signal.aborted)
            this.#status.textContent = error instanceof Error && error.message.endsWith("view.")
              ? error.message : "The message could not be loaded. Try again.";
        },
      );
    });
    return row;
  }
}

export function findInConversation(finder: () => Finder | undefined): void {
  let style: HTMLStyleElement | undefined;
  let open: { readonly popover: HTMLElement; readonly panel: Panel } | undefined;
  document.addEventListener("input", (event) => {
    const field = event.target;
    if (!(field instanceof HTMLInputElement)) return;
    const popover = field.closest<HTMLElement>(POPOVER);
    if (popover == null || finder() == null) return;
    if (style == null) {
      style = document.createElement("style");
      // The page's own line speaks of the loaded messages only.
      style.textContent = `${POPOVER}:has([data-whole-conversation]) [role=listbox]:not(:has([role=option])){display:none}`;
      document.head.append(style);
    }
    if (open?.popover !== popover) {
      open?.panel.end();
      open = { popover, panel: new Panel(popover, finder) };
    }
    open.panel.ask(field.value);
  });
}
