import { isTruthy } from "../gui/truth.ts";
// Bridge two inputs which the original phone page drops before it sends a request.
import { screen } from "./prompt-guard.ts";

const queued = '[data-mobile-pending-panel="queued"]';
const row = "[data-mobile-pending-row]";
const target = "[data-pending-edit-target]";

/** The Edit menu closes with the same 480 ms tap suppression used to
 * protect a row from the touch that dismissed its menu. This also suppresses
 * Edit itself. Activate only that row's existing editor after dismissal. */
export function phoneEdit(available: () => boolean): void {
  let picked: HTMLElement | undefined;
  let pending: number | undefined;
  function cancel(): void {
    clearTimeout(pending);
    pending = undefined;
  }
  globalThis.addEventListener("pointerdown", cancel, true);
  globalThis.addEventListener("keydown", cancel, true);
  globalThis.addEventListener("pagehide", cancel);
  document.addEventListener("click", (event) => {
    if (!(event.target instanceof Element)) return;
    cancel();
    const button = event.target.closest('button[aria-label="message actions"]');
    const previous = picked;
    picked = undefined;
    if (button?.closest(queued) != null) {
      picked = button.closest<HTMLElement>(row) ?? undefined;
      return;
    }
    const item = event.target.closest('[role="menuitem"]');
    if (previous == null || item?.textContent.trim() !== "Edit" ||
        (item.closest('[role="menu"]')?.textContent.includes("Cancel and keep in Drafts")) !== true) return;
    const area = previous.querySelector<HTMLElement>(target);
    const session = screen();
    if (area == null || session?.startsWith("n-") !== true || !available()) return;
    const original = area.textContent;
    pending = window.setTimeout(() => {
      if (document.hidden || !available() || screen() !== session ||
          area.getClientRects().length === 0 || area.closest(row) !== previous ||
          area.textContent !== original || document.querySelector('[data-mobile-pending-editor]') != null) return;
      area.click();
    }, 510);
  }, true);
}

type Open = (request: { kind: "pinned_doc"; id: string }) => void;

/** Capture the address before session restoration clears it. Desktop owns its
 * own route. On mobile use the same sheet as choosing a pin in the sidebar. */
export function phonePin(available: () => boolean): void {
  const hash = location.hash;
  const match = /^#pinned-docs\/(n-pin-[a-z0-9]{1,154})$/.exec(hash)?.[1];
  if ((match == null || match === "")) return;
  const id = match;
  const stop = new AbortController();
  const signal = stop.signal;
  let open: Open | undefined;
  const observer = new MutationObserver(show);
  function show(): void {
    if (signal.aborted || open == null || !available() || document.querySelector("[data-mobile-product]") == null) return;
    stop.abort();
    followSheet(id, hash);
    open({ kind: "pinned_doc", id });
  }
  Object.assign(globalThis, { matrixPhonePin: (handler: Open) => { open = handler; show(); } });
  const cancel = (): void => stop.abort();
  const timer = setTimeout(cancel, 30000);
  signal.addEventListener("abort", () => {
    observer.disconnect();
    clearTimeout(timer);
    Reflect.deleteProperty(globalThis, "matrixPhonePin");
  });
  for (const event of ["pointerdown", "keydown", "pagehide"])
    globalThis.addEventListener(event, cancel, { capture: true, signal });
  globalThis.addEventListener("hashchange", () => {
    if (location.hash !== "" && location.hash !== hash) cancel();
  }, { signal });
  globalThis.addEventListener("matrix-connected", show, { signal });
  observer.observe(document.documentElement, { childList: true, subtree: true });
}

// The first session selection clears standalone hashes. Restore just this
// link while its sheet is mounted so a reload can recover the same document.
function followSheet(id: string, hash: string): void {
  let sheet: Element | null = null;
  const observer = new MutationObserver(() => {
    if (sheet?.isConnected === true) return;
    if (sheet != null) {
      observer.disconnect();
      if (location.hash === hash) history.replaceState(history.state, "", location.pathname + location.search);
      return;
    }
    sheet = document.querySelector(`[data-mobile-pinned-doc="${id}"]`);
    if (sheet == null) return;
    clearTimeout(timer);
    if (location.hash === "") history.replaceState(history.state, "", hash);
  });
  const timer = setTimeout(() => observer.disconnect(), 30000);
  observer.observe(document.body, { childList: true, subtree: true });
}

/** A sheet can mount on touch release. The same tap's compatibility click
 * may then hit its scrim, even though the press began on the page below. */
export function guardSheetOpening(): void {
  const scrim = "[data-obsidian-sheet-scrim]";
  let touch: { id: number; start: Element | null; released?: number } | undefined;
  window.addEventListener("pointerdown", event => {
    touch = event.pointerType === "touch" && event.target instanceof Element
      ? { id: event.pointerId, start: event.target.closest(scrim) } : undefined;
  }, true);
  window.addEventListener("pointercancel", () => { touch = undefined; }, true);
  window.addEventListener("pointerup", event => {
    if (touch != null && event.pointerId === touch.id) touch.released = event.timeStamp;
  }, true);
  window.addEventListener("click", event => {
    if (event.detail === 0 || touch?.released === undefined) return;
    const press = touch;
    const released=touch.released;
    touch = undefined;
    const hit = event.target instanceof Element && event.target.closest(scrim);
    if (!isTruthy(hit) || hit === press.start || event.timeStamp - released > 700) return;
    event.preventDefault();
    event.stopImmediatePropagation();
  }, true);
}
