import { CONTROLS } from "./ServiceGate";

/** Stops every way to use a held control before the page can see it, and
 * tells the reason instead. The decision itself is in serviceFunctions.ts. */
export interface HeldHint {
  readonly anchor: HTMLElement;
  readonly reason: string;
  readonly name: string;
}
let hint: HeldHint | null = null;
const readers = new Set<() => void>();
export const heldHint = (): HeldHint | null => hint;
export function subscribeHeldHint(read: () => void): () => void {
  readers.add(read);
  return () => readers.delete(read);
}
function show(next: HeldHint | null): void {
  if (hint === next || (hint && next && hint.anchor === next.anchor)) return;
  hint = next;
  for (const read of readers) read();
}

const HELD = "[data-service-later]";
/** The control the person means, and the reason of the region around it. */
function heldAt(target: EventTarget | null): HeldHint | null {
  if (!(target instanceof Element)) return null;
  const region = target.closest<HTMLElement>(HELD);
  if (!region) return null;
  const control = target.closest<HTMLElement>(CONTROLS);
  const anchor = control && region.contains(control) ? control : region;
  // Layout-only regions have no box of their own: blank space in them is not
  // a control and stays with the page.
  if (anchor === region && region.hasAttribute("data-service-region")) return null;
  const label = anchor.getAttribute("aria-label");
  return {
    anchor,
    reason: region.dataset["serviceLater"] ?? "",
    // Text on the control is read already; only a bare icon needs its name.
    name: label && !anchor.textContent?.trim() ? label : "",
  };
}

const POINTER = [
  "pointerdown",
  "pointerup",
  "mousedown",
  "mouseup",
  "touchstart",
  "touchend",
  "dblclick",
  "contextmenu",
  "dragstart",
  "beforeinput",
  "input",
  "change",
  "submit",
] as const;
const HOVER_MS = 350;

export function installServiceGuard(target: Window = window): () => void {
  const off = new AbortController();
  const options = { capture: true, signal: off.signal } as const;
  let timer: ReturnType<typeof setTimeout> | undefined;
  // A sheet focuses its first control when it opens. That is no question.
  let keys = false;
  target.addEventListener("pointerdown", () => { keys = false; }, options);
  target.addEventListener("keydown", () => { keys = true; }, options);
  const block = (event: Event): HeldHint | null => {
    const held = heldAt(event.target);
    if (!held) return null;
    event.stopImmediatePropagation();
    return held;
  };
  for (const type of POINTER)
    target.addEventListener(
      type,
      (event) => {
        // The default stays: a press may focus the control or scroll the list.
        if (block(event) && !/^(pointer|mouse|touch)/.test(type) && event.cancelable)
          event.preventDefault();
      },
      { ...options, passive: false },
    );
  target.addEventListener(
    "click",
    (event) => {
      const held = block(event);
      if (!held) return show(null);
      event.preventDefault();
      clearTimeout(timer);
      show(held);
    },
    options,
  );
  target.addEventListener(
    "keydown",
    (event) => {
      if (event.key === "Escape") return show(null);
      if (event.key !== "Enter" && event.key !== " ") return;
      const held = block(event);
      if (!held) return;
      event.preventDefault();
      show(held);
    },
    options,
  );
  target.addEventListener(
    "focusin",
    (event) => {
      const held = heldAt(event.target);
      if (held && keys)
        show(held);
      else if (hint && !hint.anchor.contains(event.target as Node)) show(null);
    },
    options,
  );
  target.addEventListener(
    "pointerover",
    (event) => {
      if (event.pointerType !== "mouse") return;
      clearTimeout(timer);
      const held = heldAt(event.target);
      if (held) timer = setTimeout(() => show(held), HOVER_MS);
      else if (hint && !hint.anchor.matches(":focus-visible")) show(null);
    },
    options,
  );
  const moved = (event: Event): void => {
    // A transcript that follows new text scrolls beside the control.
    if (hint && event.target instanceof Node && event.target.contains(hint.anchor)) show(null);
  };
  target.addEventListener("scroll", moved, { ...options, passive: true });
  return () => {
    clearTimeout(timer);
    off.abort();
    show(null);
  };
}
